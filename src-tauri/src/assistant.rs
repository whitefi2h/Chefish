use crate::db;
use db::{ApiError, Command, Result};
use rusqlite::{backup::Backup, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use uuid::Uuid;

fn fail(code: &str, message: &str) -> ApiError {
    ApiError {
        code: code.into(),
        message: message.into(),
    }
}
pub struct Proposal {
    created: Instant,
    command: Command,
    request: String,
    destructive: bool,
}
#[derive(Default)]
pub struct Proposals(pub Mutex<HashMap<String, Proposal>>);

// Never send binary media or model credentials as conversational context.
fn without_media(v: &mut Value) {
    match v {
        Value::Object(o) => {
            o.remove("media");
            o.remove("image");
            for v in o.values_mut() {
                without_media(v);
            }
        }
        Value::Array(a) => {
            for v in a {
                without_media(v);
            }
        }
        _ => (),
    }
}
pub fn context(conn: &Connection, week: Option<&str>) -> Result<Value> {
    let today = db::shopping::local_today(conn)?;
    let week = context_week(conn, week, &today)?;
    let mut snapshot = db::snapshot(conn)?;
    snapshot.as_object_mut().unwrap().remove("preferences");
    let preferences = db::preferences::for_kitchen(conn)?;
    if let Some(lots)=snapshot["lots"].as_array_mut() {
        lots.retain(|lot|lot["stockPresent"]!=false);
        for lot in lots {
            if preferences.inventory_mode=="rough" || lot["measurement"]=="level" {
                lot.as_object_mut().unwrap().remove("quantity");
                lot["measurement"]=json!("level");
            }
        }
    }
    without_media(&mut snapshot);
    fn compact(v: &mut Value) {
        match v {
            Value::Object(o) => {
                if let Some(steps) = o.remove("steps") {
                    o.insert(
                        "stepCount".into(),
                        json!(steps.as_array().map_or(0, Vec::len)),
                    );
                    o.remove("stepTitles");
                }
                for value in o.values_mut() {
                    compact(value);
                }
            }
            Value::Array(a) => {
                for value in a {
                    compact(value);
                }
            }
            _ => (),
        }
    }
    compact(&mut snapshot);
    snapshot["recipeTags"] = db::recipe_tags::ai_catalog(conn)?;
    Ok(
        json!({"today":today,"weekStart":week,"snapshot":snapshot,"preferences":{"inventoryMode":preferences.inventory_mode,"defaultServings":preferences.default_servings,"taste":preferences.taste,"restrictions":preferences.restrictions,"equipment":preferences.equipment},"shopping":db::shopping::forecast(conn,&week)?,"ingredientDefaultUnits":db::ingredient_standard::default_units(),"toolResults":[]}),
    )
}

pub fn routing_context(conn: &Connection, week: Option<&str>) -> Result<Value> {
    let today = db::shopping::local_today(conn)?;
    let week = context_week(conn, week, &today)?;
    let revision: String = conn.query_row(
        "SELECT value FROM app_settings WHERE key='data_revision'",
        [],
        |row| row.get(0),
    )?;
    let preferences = db::preferences::for_kitchen(conn)?;
    let mut recipes = conn.prepare(
        "SELECT substr(v.name,1,36) FROM recipes r JOIN recipe_revisions v ON v.id=r.current_revision_id WHERE r.archived=0 ORDER BY r.rowid DESC LIMIT 12",
    )?;
    let recipe_names = recipes
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut stock = conn.prepare(
        "SELECT substr(i.name,1,36) FROM ingredients i WHERE EXISTS(
            SELECT 1 FROM inventory_lots l LEFT JOIN inventory_measurements m ON m.lot_id=l.id
            WHERE l.ingredient_id=i.id AND coalesce(m.level>=0, l.amount_decimal<>'0')
            AND NOT EXISTS(SELECT 1 FROM app_settings WHERE key='inventory_deleted:'||l.id))
         ORDER BY i.rowid DESC LIMIT 12",
    )?;
    let stock_names = stock
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(json!({
        "today": today, "weekStart": week, "snapshot": {"dataRevision": revision},
        "index": {"recipeNameSample":recipe_names,"inventoryNameSample":stock_names},
        "preferences": {"inventoryMode": preferences.inventory_mode, "defaultServings": preferences.default_servings},
        "toolResults": [],
    }))
}

pub fn local_purchase(
    conn: &Connection,
    local: &Value,
    messages: &Value,
) -> Result<Option<Vec<Value>>> {
    let Some(targets) = purchase_targets(messages) else {
        return Ok(None);
    };
    let mut stock = local.clone();
    stock["snapshot"]["seasonings"] = db::seasonings::supplies(conn)?;
    stock["shopping"] = db::shopping::forecast(conn, local["weekStart"].as_str().unwrap())?;
    Ok(match_purchase_targets(&stock, targets))
}

fn context_week(conn: &Connection, week: Option<&str>, today: &str) -> Result<String> {
    match week {
        Some(week) => Ok(week.to_owned()),
        None => Ok(conn.query_row(
            "SELECT date(?1,'-'||((CAST(strftime('%w',?1) AS INTEGER)+6)%7)||' days')",
            [today],
            |r| r.get(0),
        )?),
    }
}

// Recognize a dated receipt list before constructing any model context.
struct ReceiptItem<'a> {
    name: &'a str,
    amount: Option<(&'a str, &'a str)>,
}

enum ReceiptDate<'a> {
    Relative(&'static str),
    Calendar(&'a str),
}

fn receipt_items(messages: &Value) -> Option<(ReceiptDate<'_>, Vec<ReceiptItem<'_>>)> {
    let latest = messages.as_array()?.last()?;
    if latest["role"] != "user" {
        return None;
    }
    let (prefix, list) = latest["content"].as_str()?.trim().split_once(['：', ':'])?;
    let date = match prefix.trim().strip_suffix("入库")?.trim() {
        "" | "帮我" | "食材" | "今天" | "今日" => ReceiptDate::Relative("+0 days"),
        "昨天" | "昨日" => ReceiptDate::Relative("-1 day"),
        "前天" => ReceiptDate::Relative("-2 days"),
        date if db::valid_date(date) => ReceiptDate::Calendar(date),
        _ => return None,
    };
    let items = list
        .trim()
        .trim_end_matches(['。', '！', '!'])
        .split(['、', '，', ',', '\n'])
        .map(|entry| {
            let entry = entry.trim();
            let (name, amount) = if let Some(start) = entry.find(|c: char| c.is_ascii_digit()) {
                let (name, amount) = entry.split_at(start);
                let unit_start = amount.find(|c: char| !c.is_ascii_digit() && c != '.')?;
                let (quantity, unit) = amount.split_at(unit_start);
                let unit = unit.trim();
                if !matches!(
                    unit,
                    "g" | "克" | "kg" | "千克" | "ml" | "毫升" | "个" | "片" | "盒"
                ) {
                    return None;
                }
                (name.trim(), Some((quantity, unit)))
            } else {
                (entry, None)
            };
            let chinese_amount = ["个", "克", "斤", "片", "盒", "袋", "包", "瓶", "毫升"]
                .iter()
                .filter_map(|unit| name.strip_suffix(unit))
                .any(|stem| stem.ends_with(|c| "一二两三四五六七八九十百半几".contains(c)));
            if name.is_empty()
                || name.chars().count() > 30
                || !name.chars().all(|c| c.is_alphabetic() || c == ' ')
                || chinese_amount
                || [
                    "不要",
                    "不用",
                    "改成",
                    "冷藏",
                    "冷冻",
                    "常温",
                    "昨天",
                    "明天",
                    "到期",
                    "保质期",
                    "缺乏",
                    "盈余",
                    "适量",
                    "然后",
                    "顺便",
                    "用完",
                    "删除",
                    "安排",
                ]
                .iter()
                .any(|word| name.contains(word))
            {
                return None;
            }
            Some(ReceiptItem { name, amount })
        })
        .collect::<Option<Vec<_>>>()?;
    (items.len() <= 50).then_some((date, items))
}

pub fn receipt_proposal(
    conn: &Connection,
    store: &Proposals,
    messages: &Value,
    week: Option<&str>,
) -> Result<Option<Value>> {
    let Some((date, items)) = receipt_items(messages) else {
        return Ok(None);
    };
    let rough = db::measurement::rough(conn)?;
    let levels_only = db::measurement::levels_only(conn)?;
    if rough && !levels_only && items.iter().any(|item| item.amount.is_some()) {
        return Ok(None);
    }
    let today = db::shopping::local_today(conn)?;
    let received = match date {
        ReceiptDate::Relative(offset) => {
            conn.query_row("SELECT date(?1, ?2)", [&today, offset], |r| r.get(0))?
        }
        ReceiptDate::Calendar(date) => date.to_owned(),
    };
    if received > today {
        return Ok(Some(json!({"action":"none","message":"入库日期不能晚于今天，请核对日期。"})));
    }
    if !rough && items.iter().any(|item| item.amount.is_none()) {
        return Ok(Some(json!({"action":"none","message":format!(
            "当前使用精确计量，请补上每样食材的数量和单位，例如「{received}入库：橙子3个、芹菜200g」。"
        )})));
    }
    let commands = items.iter().map(|&ReceiptItem { name, amount }| {
        if let Some((quantity, unit)) = amount.filter(|_| !levels_only) {
            json!({"type":"receive_lot","draft":{"name":name,"category":"自动分类","quantity":quantity,"unit":unit,"location":"未指定","received":received,"expires":null,"precision":"exact"}})
        } else {
            json!({"type":"receive_level_lot","name":name,"category":"自动分类","level":1,"received":received})
        }
    }).collect();
    let revision: String = conn.query_row(
        "SELECT value FROM app_settings WHERE key='data_revision'",
        [],
        |r| r.get(0),
    )?;
    let mut proposal = prepare(
        conn,
        store,
        commands,
        &revision,
        &context_week(conn, week, &today)?,
    )?;
    proposal.changes.insert(0, json!({"section":"入库日期","before":"","after":received}));
    Ok(Some(
        json!({"action":"operate","proposal":proposal,"message":"已整理入库清单，请核对后确认。"}),
    ))
}

// Resolve only an explicit "already bought / cross off" statement against actual pending items.
// Ambiguous names and quantities stay with the model for clarification.
fn purchase_targets(messages: &Value) -> Option<Vec<String>> {
    let input = messages.as_array()?.last()?["content"].as_str()?;
    if input.contains('?')
        || input.contains('？')
        || input.contains("没买")
        || input.contains("还没")
        || input.chars().any(|c| c.is_ascii_digit())
    {
        return None;
    }
    if ![
        "买了",
        "买好了",
        "买齐了",
        "已购买",
        "已经买",
        "购入了",
        "勾掉",
        "勾选",
        "补齐了",
    ]
    .iter()
    .any(|s| input.contains(s))
    {
        return None;
    }
    let mut targets = input.to_string();
    for phrase in [
        "已经买好了",
        "已经买齐了",
        "已经买了",
        "已经买",
        "都买好了",
        "都买齐了",
        "都买了",
        "买好了",
        "买齐了",
        "买了",
        "已购买",
        "购入了",
        "补齐了",
        "帮我勾掉",
        "帮我勾选",
        "帮我",
        "把",
        "请",
        "已经",
        "都",
        "标记为已购买",
        "标记已购买",
    ] {
        targets = targets.replace(phrase, "");
    }
    let targets = targets
        .split(['和', '、', '，', ',', '。', '；', ';', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    if targets.is_empty() || targets.len() > 12 {
        return None;
    }
    Some(targets.into_iter().map(str::to_owned).collect())
}

#[cfg(test)]
fn purchase_intent(local: &Value, messages: &Value) -> Option<Vec<Value>> {
    match_purchase_targets(local, purchase_targets(messages)?)
}

fn match_purchase_targets(local: &Value, targets: Vec<String>) -> Option<Vec<Value>> {
    let mut commands = Vec::new();
    let supplies = local["snapshot"]["seasonings"].as_array()?;
    let lines = local["shopping"]["items"].as_array()?;
    let revision = &local["snapshot"]["dataRevision"];
    let alias = |n: &str| match n {
        "蒜" | "大蒜" | "蒜末" => "蒜".to_string(),
        "鸡翅" | "鸡翅中" => "鸡翅".to_string(),
        _ => n.to_string(),
    };
    for target in targets {
        let matches = supplies
            .iter()
            .filter(|s| db::seasonings::canonical(&target) == s["name"].as_str().unwrap_or(""))
            .collect::<Vec<_>>();
        if matches.len() == 1 {
            if matches[0]["missing"] == true {
                commands.push(json!({"type":"set_seasoning","name":matches[0]["name"],"missing":false,"expected_revision":revision}));
            }
            continue;
        }
        let matches = lines
            .iter()
            .filter(|l| {
                l["hidden"] != true
                    && l["remaining"].as_str().is_some_and(|n| n != "0")
                    && alias(&target) == alias(l["name"].as_str().unwrap_or(""))
            })
            .collect::<Vec<_>>();
        if matches.len() != 1 {
            return None;
        }
        let l = matches[0];
        if local["preferences"]["inventoryMode"]=="rough" {
            commands.push(json!({"type":"purchase_level_shopping","line_id":l["id"],"expected_version":l["version"],"ingredient_id":l["ingredientId"],"unit":l["unit"],"week_start":l["weekStart"]}));
        } else {
        commands.push(json!({"type":"record_purchase","line_id":l["id"],"expected_version":l["version"],"ingredient_id":l["ingredientId"],"unit":l["unit"],"week_start":l["weekStart"],"quantity":l["remaining"]}));
        }
    }
    let mut seen = std::collections::HashSet::new();
    commands.retain(|c| seen.insert(c.to_string()));
    Some(commands)
}
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Read {
    Recipe {
        id: String,
    },
    History {
        id: String,
    },
    Shopping {
        #[serde(rename = "weekStart")]
        week_start: String,
    },
    Cooking {
        id: String,
        servings: i64,
        date: String,
    },
}
pub fn read(conn: &Connection, value: Value) -> Result<Value> {
    let request: Read =
        serde_json::from_value(value).map_err(|_| fail("INVALID_TOOL", "读取参数不正确"))?;
    let mut out = match request {
        Read::Recipe { id } => db::recipe_history(conn, &id)?
            .as_array()
            .and_then(|v| v.first())
            .cloned()
            .ok_or_else(|| fail("NOT_FOUND", "菜谱不存在"))?,
        Read::History { id } => db::recipe_history(conn, &id)?,
        Read::Shopping { week_start } => db::shopping::forecast(conn, &week_start)?,
        Read::Cooking { id, servings, date } => db::cooking::preview(conn, &id, servings, &date)?,
    };
    without_media(&mut out);
    Ok(out)
}
const READ_BUDGET: usize = 24_000;

// Keep IDs and records intact, so a returned page can safely be used in a proposal.
fn page(rows: impl IntoIterator<Item = Value>, offset: usize) -> Value {
    let mut items = Vec::new();
    let mut used = 0;
    let mut next = None;
    for (i, row) in rows.into_iter().enumerate().skip(offset) {
        let size = row.to_string().len() + 1;
        if size > READ_BUDGET && items.is_empty() {
            return json!({"items":[],"nextOffset":i+1,"error": {"code":"RECORD_TOO_LARGE", "message":"当前单条记录过长。可读取下一页。"}});
        }
        if items.len() == 30 || used + size > READ_BUDGET {
            next = Some(i);
            break;
        }
        used += size;
        items.push(row);
    }
    json!({"items":items,"nextOffset":next})
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Lookup {
    Recipe {
        id: String,
        #[serde(rename = "revisionId")]
        revision_id: Option<String>,
        #[serde(rename = "stepOffset")]
        step_offset: Option<usize>,
    },
    Recipes {
        #[serde(default)]
        query: String,
        #[serde(default)]
        archived: bool,
        #[serde(default)]
        offset: usize,
    },
    Inventory {
        #[serde(default)]
        query: String,
        #[serde(default)]
        offset: usize,
    },
    Plans {
        #[serde(rename = "weekStart")]
        week_start: String,
        #[serde(default)]
        offset: usize,
    },
    Notes {
        id: String,
        #[serde(default)]
        offset: usize,
    },
    InventoryHistory {
        #[serde(rename = "lotId")]
        lot_id: String,
        #[serde(default)]
        offset: usize,
    },
    History {
        id: String,
        #[serde(default)]
        offset: usize,
    },
    Shopping {
        #[serde(rename = "weekStart")]
        week_start: String,
        #[serde(default)]
        query: String,
        #[serde(default)]
        offset: usize,
    },
    Kitchen {
        section: String,
        #[serde(default)]
        offset: usize,
    },
}

pub fn read_for_chat(conn: &Connection, request: &Value) -> Result<Value> {
    if request["kind"] == "cooking" {
        return Ok(limit_record(read(conn, request.clone())?));
    }
    let lookup: Lookup = serde_json::from_value(request.clone())
        .map_err(|_| fail("INVALID_TOOL", "读取参数不正确"))?;
    match lookup {
        Lookup::Recipe {
            id,
            revision_id,
            step_offset,
        } => {
            let mut recipe = db::recipe_for_assistant(conn, &id, revision_id.as_deref())?;
            if let Some(offset) = step_offset {
                let rows = recipe["steps"].as_array().unwrap().iter().enumerate().map(
                    |(i, step)| json!({"number":i+1,"body":step,"title":recipe["stepTitles"][i]}),
                );
                return Ok(page(rows, offset));
            }
            if recipe.to_string().len() > READ_BUDGET {
                let fields = recipe.as_object_mut().unwrap();
                let steps = fields.remove("steps").unwrap();
                fields.remove("stepTitles");
                fields.insert("stepCount".into(), json!(steps.as_array().unwrap().len()));
                fields.insert("nextStepOffset".into(), json!(0));
            }
            Ok(limit_record(recipe))
        }
        Lookup::Recipes {
            query,
            archived,
            offset,
        } => {
            let mut stmt = conn.prepare(
                "SELECT r.id,v.id,v.name,c.name,v.minutes,v.servings,EXISTS(SELECT 1 FROM favorite_recipes f WHERE f.recipe_id=r.id) FROM recipes r
                 JOIN recipe_revisions v ON v.id=r.current_revision_id JOIN categories c ON c.id=r.category_id
                 WHERE r.archived=?1 AND (?2='' OR instr(lower(v.name),lower(?2))>0
                 OR EXISTS(SELECT 1 FROM recipe_ingredients ri JOIN ingredients i ON i.id=ri.ingredient_id
                 WHERE ri.revision_id=v.id AND instr(lower(i.name),lower(?2))>0))
                 ORDER BY r.rowid",
            )?;
            let query = db::ingredient_standard::name(query.trim());
            let rows = stmt.query_map(rusqlite::params![archived, query], |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"revisionId":r.get::<_,String>(1)?,"name":r.get::<_,String>(2)?,"category":r.get::<_,String>(3)?,"minutes":r.get::<_,i64>(4)?,"servings":r.get::<_,i64>(5)?,"favorite":r.get::<_,bool>(6)?}))
            })?.collect::<std::result::Result<Vec<_>,_>>()?;
            Ok(page(rows, offset))
        }
        Lookup::Inventory { query, offset } => {
            let rough = db::measurement::rough(conn)?;
            let query = db::ingredient_standard::name(query.trim()).to_lowercase();
            let mut stmt = conn.prepare(
                "SELECT i.name,c.name FROM ingredients i JOIN categories c ON c.id=i.category_id WHERE i.id=?1",
            )?;
            let mut rows = Vec::new();
            for mut lot in db::inventory_rows(conn)? {
                let (name, category): (String, String) = stmt
                    .query_row([lot["ingredientId"].as_str().unwrap()], |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })?;
                let name = db::ingredient_standard::name(&name);
                if !name.to_lowercase().contains(&query) {
                    continue;
                }
                lot["name"] = json!(name);
                lot["category"] = json!(category);
                if rough || lot["measurement"] == "level" {
                    lot.as_object_mut().unwrap().remove("quantity");
                    if lot["level"].is_null() {
                        lot["level"] = if lot["stockPresent"] == true {
                            json!(1)
                        } else {
                            json!(-1)
                        };
                    }
                }
                rows.push(lot);
            }
            Ok(page(rows, offset))
        }
        Lookup::Plans { week_start, offset } => {
            if !db::valid_date(&week_start) {
                return Err(fail("INVALID_DATE", "菜单周需使用起始日期 YYYY-MM-DD"));
            }
            let mut stmt = conn.prepare(
                "SELECT p.id,p.day,p.meal,coalesce(v.name,p.custom_title),p.servings,p.version,
                        v.recipe_id,p.recipe_revision_id,p.cooking_session_id IS NOT NULL
                 FROM planned_meals p LEFT JOIN recipe_revisions v ON v.id=p.recipe_revision_id
                 WHERE p.removed=0 AND p.day>=?1 AND p.day<date(?1,'+7 days')
                 ORDER BY p.day,p.meal,p.sort_order,p.rowid",
            )?;
            let rows = stmt.query_map([&week_start], |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"day":r.get::<_,String>(1)?,"meal":r.get::<_,String>(2)?,"name":r.get::<_,String>(3)?,"servings":r.get::<_,i64>(4)?,"version":r.get::<_,i64>(5)?,"recipeId":r.get::<_,Option<String>>(6)?,"recipeRevisionId":r.get::<_,Option<String>>(7)?,"completed":r.get::<_,bool>(8)?}))
            })?.collect::<std::result::Result<Vec<_>,_>>()?;
            let mut result = page(rows, offset);
            result["extraMeals"] = limit_record(json!(db::planner::meals_for_week(conn, &week_start)?
                .into_iter().filter_map(|(name, enabled)| enabled.then_some(name)).collect::<Vec<_>>()));
            Ok(result)
        }
        Lookup::Notes { id, offset } => {
            let mut stmt = conn.prepare("SELECT id,recipe_revision_id,date,note FROM cooking_notes WHERE recipe_id=?1 ORDER BY rowid DESC")?;
            let rows = stmt.query_map([&id], |r| {
                Ok(json!({"id":r.get::<_,String>(0)?,"recipeId":id,"revisionId":r.get::<_,String>(1)?,"date":r.get::<_,String>(2)?,"note":r.get::<_,String>(3)?}))
            })?.collect::<std::result::Result<Vec<_>,_>>()?;
            Ok(page(rows, offset))
        }
        Lookup::InventoryHistory { lot_id, offset } => {
            let rows = db::inventory_events_for_lot(conn, Some(&lot_id))?;
            Ok(page(rows, offset))
        }
        Lookup::History { id, offset } => {
            let mut stmt = conn.prepare("SELECT id,revision_number,name,created_at FROM recipe_revisions WHERE recipe_id=?1 ORDER BY revision_number DESC")?;
            let rows = stmt.query_map([&id], |r| {
                Ok(json!({"id":id,"revisionId":r.get::<_,String>(0)?,"revisionNumber":r.get::<_,i64>(1)?,"name":r.get::<_,String>(2)?,"createdAt":r.get::<_,String>(3)?}))
            })?.collect::<std::result::Result<Vec<_>,_>>()?;
            Ok(page(rows, offset))
        }
        Lookup::Shopping {
            week_start,
            query,
            offset,
        } => {
            let mut shopping = db::shopping::forecast(conn, &week_start)?;
            let query = db::ingredient_standard::name(query.trim()).to_lowercase();
            let rows = shopping["items"]
                .as_array_mut()
                .unwrap()
                .drain(..)
                .filter(|row| {
                    row["name"]
                        .as_str()
                        .is_some_and(|name| name.to_lowercase().contains(&query))
                });
            let mut result = page(rows, offset);
            result["weekStart"] = json!(week_start);
            Ok(result)
        }
        Lookup::Kitchen { section, offset } => {
            match section.as_str() {
                "preferences" => {
                    let p = db::preferences::for_kitchen(conn)?;
                    Ok(limit_record(
                        json!({"defaultServings":p.default_servings,"inventoryMode":p.inventory_mode,"taste":p.taste,"restrictions":p.restrictions,"equipment":p.equipment}),
                    ))
                }
                "seasonings" => Ok(page(
                    db::seasonings::supplies(conn)?
                        .as_array_mut()
                        .unwrap()
                        .drain(..),
                    offset,
                )),
                "recipe_tags" => Ok(page(
                    db::recipe_tags::ai_catalog(conn)?
                        .as_array_mut()
                        .unwrap()
                        .drain(..),
                    offset,
                )),
                "ingredient_categories" => {
                    let mut stmt = conn.prepare("SELECT name FROM categories WHERE kind='ingredient' ORDER BY sort_order,rowid")?;
                    let rows = stmt
                        .query_map([], |r| r.get::<_, String>(0))?
                        .collect::<std::result::Result<Vec<_>, _>>()?;
                    Ok(page(rows.into_iter().map(|row| json!(row)), offset))
                }
                "memo" => {
                    let memo: String = conn.query_row(
                        "SELECT value FROM app_settings WHERE key='shopping_memo'",
                        [],
                        |r| r.get(0),
                    )?;
                    Ok(limit_record(json!({"memo":memo})))
                }
                "ingredient_units" => Ok(limit_record(
                    db::ingredient_standard::default_units().clone(),
                )),
                "inspiration" => Ok(limit_record(db::weekly_inspiration::weeks(conn)?)),
                _ => Err(fail("INVALID_TOOL", "未知的厨房数据类型")),
            }
        }
    }
}

pub fn push_chat_result(local: &mut Value, request: Value, result: Value) {
    let results = local["toolResults"].as_array_mut().unwrap();
    results.push(json!({"request":request,"result":result}));
    while results.len() > 1
        && results
            .iter()
            .map(|row| row.to_string().len())
            .sum::<usize>()
            > 64_000
    {
        results.remove(0);
    }
}

pub fn limit_record(value: Value) -> Value {
    if value.to_string().len() <= READ_BUDGET {
        value
    } else {
        json!({"error":{"code":"RECORD_TOO_LARGE","message":"这次读取的内容过长，请缩小范围后再读取。"}})
    }
}

fn destructive(c: &Command) -> bool {
    matches!(
        c,
        Command::DeleteRecipe { .. }
            | Command::DeleteLot { .. }
            | Command::RemoveSeasoning { .. }
            | Command::DeleteNote { .. }
            | Command::RemovePlan { .. }
            | Command::RemoveShopping { .. }
            | Command::HideShopping { .. }
            | Command::RemoveCategory { .. }
    ) || matches!(c,Command::ChangeLot{operation,..} if operation=="discard")
}
fn label(c: &Command) -> &'static str {
    match c {
        Command::SaveRecipeTagDefinitions { .. }
        | Command::SetRecipeTags { .. }
        | Command::ResetRecipeTagVisibility { .. }
        | Command::MergeRecipeTags { .. }
        | Command::ResolveLegacyRecipeTag { .. } => "修改菜谱标签",
        Command::MaintainKitchen { .. } => "整理厨房信息",
        Command::UndoMaintenance { .. } => "撤销厨房整理",
        Command::SaveIngredientRule { .. } => "保存食材对应关系",
        Command::RemoveSeasoning { .. } => "移除常备调料",
        Command::RecordPurchase { .. } => "标记已购买",
        Command::SetSeasoning { .. } => "更新调料余缺",
        Command::SavePlan { .. } => "安排或调整菜单",
        Command::RemovePlan { .. } => "移除菜单",
        Command::CreateRecipe { .. } => "创建菜谱",
        Command::ReviseRecipe { .. } => "更新菜谱版本",
        Command::DeleteRecipe { .. } => "删除菜谱",
        Command::ArchiveRecipe { .. } => "归档菜谱",
        Command::RestoreRecipe { .. } => "恢复菜谱",
        Command::Favorite { .. } => "调整收藏",
        Command::Inspiration { .. } => "调整周灵感",
        Command::SetWeekMeal { .. } => "调整每周餐次",
        Command::CreateNote { .. } => "新增手记",
        Command::EditNote { .. } => "编辑手记",
        Command::DeleteNote { .. } => "删除手记",
        Command::ReceiveLevelLot { .. } => "食材入库",
        Command::SetStockLevel { .. } => "调整剩余状态",
        Command::EditLevelLot { .. } => "编辑食材属性",
        Command::PurchaseLevelShopping { .. } => "购买并入库",
        Command::CompleteLevelCooking { .. } => "完成烹饪并记录剩余状态",
        Command::ReceiveLot { .. } => "食材入库",
        Command::EditLot { .. } => "编辑食材属性",
        Command::DeleteLot { .. } => "删除食材批次",
        Command::ClassifyInventory { .. } => "自动分类库存食材",
        Command::SetLotExpiry { .. } => "更新批次到期日期",
        Command::ChangeLot { operation, .. } => match operation.as_str() {
            "correct" => "校正库存剩余量",
            "use" => "使用食材",
            "discard" => "丢弃食材",
            "move" => "转移库位",
            _ => "调整库存",
        },
        Command::UndoInventory { .. } | Command::ReverseInventoryEvent { .. } => "撤销库存操作",
        Command::SaveShopping { .. } => "调整采购项目",
        Command::PurchaseShopping { .. } => "购买并入库",
        Command::ReceiveShopping { .. } => "采购收货",
        Command::RemoveShopping { .. } | Command::HideShopping { .. } => "移除采购项目",
        Command::RefreshShopping { .. } => "更新采购需求",
        Command::SaveShoppingMemo { .. } => "保存采购备忘",
        Command::CompleteCooking { .. } => "完成烹饪并记录消耗",
        Command::UndoCooking { .. } => "撤销烹饪",
        _ => "调整分类",
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    id: String,
    operations: Vec<String>,
    changes: Vec<Value>,
    destructive: bool,
    expected_revision: String,
}
fn item_name(snapshot: &Value, id: &Value) -> String {
    for key in ["recipes", "archivedRecipes", "ingredients"] {
        if let Some(rows) = snapshot[key].as_array() {
            if let Some(v) = rows.iter().find(|v| v["id"] == *id) {
                return v["name"].as_str().unwrap_or("").into();
            }
        }
    }
    "未命名项目".into()
}
fn display(v: &Value, snapshot: &Value, section: &str) -> String {
    if v.is_null() {
        return "无".into();
    }
    let s = |key: &str| {
        v[key].as_str().map(str::to_string).unwrap_or_else(|| {
            if v[key].is_null() {
                String::new()
            } else {
                v[key].to_string()
            }
        })
    };
    match section {
        "plans" => format!(
            "{} {} · {} · {}人{}",
            s("day"),
            s("meal"),
            v["recipeSnapshot"]["name"]
                .as_str()
                .or(v["customTitle"].as_str())
                .map(str::to_string)
                .unwrap_or_else(|| item_name(snapshot, &v["recipeId"])),
            s("servings"),
            if v["cooking"].is_object() {
                format!(
                    " · 已完成烹饪 · {} · 心得：{}",
                    v["cooking"]["date"].as_str().unwrap_or(""),
                    v["cooking"]["note"].as_str().unwrap_or("")
                )
            } else {
                String::new()
            }
        ),
        "lots" if v["measurement"]=="level" || snapshot["preferences"]["inventoryMode"]=="rough" => format!("{} · {}",item_name(snapshot,&v["ingredientId"]),match v["level"].as_i64(){Some(-1)=>"已用完",Some(0)=>"缺乏",Some(1)=>"充足",Some(2)=>"盈余",_=>"未估计"}),
        "lots" => format!(
            "{} · {} {} · {} · 购于{} · 到期{}",
            item_name(snapshot, &v["ingredientId"]),
            s("quantity"),
            s("unit"),
            s("location"),
            s("received"),
            v["expires"].as_str().unwrap_or("未记录")
        ),
        "ingredients" => format!("{} · {}", s("name"), s("category")),
        "seasonings" => format!(
            "{} · {}",
            s("name"),
            if v["missing"] == true {
                "缺少，需补购"
            } else {
                "备有"
            }
        ),
        "logs" => format!(
            "{} · {}\n{}",
            item_name(snapshot, &v["recipeId"]),
            s("date"),
            s("note")
        ),
        "recipes" | "archivedRecipes" => {
            let amounts = v["requirements"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|i| {
                            format!(
                                "{}：{} {} {}",
                                if v["ingredientKinds"][item_name(snapshot, &i["ingredientId"])]
                                    .as_bool()
                                    .unwrap_or(false)
                                {
                                    "调料"
                                } else {
                                    "食材"
                                },
                                item_name(snapshot, &i["ingredientId"]),
                                i["quantity"].as_str().unwrap_or(""),
                                i["unit"].as_str().unwrap_or("")
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("；")
                })
                .unwrap_or_default();
            let text = v["textIngredients"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|i| {
                            format!(
                                "{}：{} {}",
                                if v["ingredientKinds"][i["name"].as_str().unwrap_or("")]
                                    .as_bool()
                                    .unwrap_or(false)
                                {
                                    "调料"
                                } else {
                                    "食材"
                                },
                                i["name"].as_str().unwrap_or(""),
                                i["amountText"].as_str().unwrap_or("")
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("；")
                })
                .unwrap_or_default();
            format!(
                "{} · {} · {}分钟 · {}人\n{}\n{}；{}\n调味备注：{}\n{}\n步骤原图：{}张 · 封面：{}\n来源：{}",
                s("name"),
                s("category"),
                s("minutes"),
                s("servings"),
                s("subtitle"),
                amounts,
                text,
                s("seasoning"),
                v["steps"]
                    .as_array()
                    .map(|a| a
                        .iter()
                        .enumerate()
                        .map(|(i, b)| format!("{}. {}\n{}", i + 1, v["stepTitles"][i].as_str().unwrap_or(""),b.as_str().unwrap_or("")))
                        .collect::<Vec<_>>()
                        .join("\n"))
                    .unwrap_or_default(),
                v["media"]["steps"].as_array().map_or(0,Vec::len),
                if v["media"]["cover"].is_string(){"已保存"}else{"无"},
                v["source"]["url"].as_str().unwrap_or("原创或未记录")
            )
        }
        "shopping" => format!(
            "{} · 需求{} {} · 待买{} · {}",
            s("name"),
            s("required"),
            s("unit"),
            s("shortage"),
            s("status")
        ),
        _ => v
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| v.to_string()),
    }
}
pub fn changes(before: &Value, after: &Value) -> Vec<Value> {
    let mut result = Vec::new();
    for (key, title) in [
        ("recipes", "菜谱"),
        ("archivedRecipes", "归档菜谱"),
        ("plans", "菜单"),
        ("lots", "库存"),
        ("logs", "手记"),
        ("ingredients", "食材分类"),
        ("seasonings", "调料"),
    ] {
        let empty = Vec::new();
        let a = before[key].as_array().unwrap_or(&empty);
        let b = after[key].as_array().unwrap_or(&empty);
        for old in a {
            let new = b
                .iter()
                .find(|v| v["id"] == old["id"])
                .unwrap_or(&Value::Null);
            let x = display(old, before, key);
            let y = display(new, after, key);
            if x != y {
                result.push(json!({"section":title,"before":x,"after":y}));
            }
        }
        for new in b {
            if !a.iter().any(|v| v["id"] == new["id"]) {
                result.push(json!({"section":title,"before":"无","after":display(new,after,key)}));
            }
        }
    }
    for (key, title) in [
        ("favorites", "收藏"),
        ("inspiration", "周灵感"),
        ("recipeCategories", "菜谱分类"),
        ("ingredientCategories", "食材分类"),
        ("memo", "采购备忘"),
    ] {
        if before[key] != after[key] {
            let show = |s: &Value| {
                if ["favorites", "inspiration"].contains(&key) {
                    s[key]
                        .as_array()
                        .map(|a| {
                            a.iter()
                                .map(|id| item_name(s, id))
                                .collect::<Vec<_>>()
                                .join("、")
                        })
                        .unwrap_or_default()
                } else {
                    s[key].as_str().map(str::to_string).unwrap_or_else(|| {
                        s[key]
                            .as_array()
                            .map(|a| {
                                a.iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join("、")
                            })
                            .unwrap_or_default()
                    })
                }
            };
            result.push(json!({"section":title,"before":show(before),"after":show(after)}));
        }
    }
    if before["inspirationWeeks"] != after["inspirationWeeks"]
        && before["inspiration"] == after["inspiration"]
    {
        let show = |s: &Value| {
            s["inspirationWeeks"]
                .as_object()
                .map(|weeks| {
                    weeks
                        .iter()
                        .map(|(week, ids)| {
                            format!(
                                "{}：{}",
                                week,
                                ids.as_array()
                                    .map(|ids| ids
                                        .iter()
                                        .map(|id| item_name(s, id))
                                        .collect::<Vec<_>>()
                                        .join("、"))
                                    .unwrap_or_default()
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("；")
                })
                .unwrap_or_default()
        };
        result.push(json!({"section":"周灵感","before":show(before),"after":show(after)}));
    }
    result
}
pub fn prepare(
    conn: &Connection,
    store: &Proposals,
    raw: Vec<Value>,
    expected: &str,
    week: &str,
) -> Result<Preview> {
    if raw.is_empty() || raw.len() > 50 {
        return Err(fail("INVALID_TOOL", "提案需要1–50项操作"));
    }
    let commands: Vec<Command> = raw
        .into_iter()
        .enumerate()
        .map(|(i, v)| {
            {
                let mut v = crate::assistant_commands::normalize(v);
                if v["type"] == "inspiration" && v["week_start"].is_null() {
                    v["week_start"] = json!(week);
                }
                serde_json::from_value(v)
            }
            .map_err(|e| format!("第{}项：{}", i + 1, e))
        })
        .collect::<std::result::Result<_, _>>()
        .map_err(|e| fail("INVALID_TOOL", &format!("助手操作格式不正确：{}", e)))?;
    if commands.iter().any(|c| matches!(c, Command::Batch { .. })) {
        return Err(fail("INVALID_TOOL", "不支持嵌套提案"));
    }
    let before = db::snapshot(conn)?;
    if before["dataRevision"] != expected {
        return Err(fail("STALE_REVISION", "数据已变化，请重新生成提案"));
    }
    let mut sandbox = Connection::open_in_memory()?;
    Backup::new(conn, &mut sandbox)?.run_to_completion(100, Duration::from_millis(0), None)?;
    sandbox.execute_batch("PRAGMA foreign_keys=ON;")?;
    if db::measurement::levels_only(conn)? {
        db::measurement::enable_levels_only(&sandbox)?;
    }
    let request = Uuid::new_v4().to_string();
    let command = Command::Batch {
        expected_revision: expected.into(),
        commands: commands.clone(),
    };
    db::execute(&mut sandbox, &request, command.clone())?;
    let after = db::snapshot(&sandbox)?;
    let mut diff = changes(&before, &after);
    let shop_before = db::shopping::forecast(conn, week)?;
    let shop_after = db::shopping::forecast(&sandbox, week)?;
    if shop_before != shop_after {
        diff.push(json!({"section":"采购预测","before":shopping_text(&shop_before),"after":shopping_text(&shop_after)}));
    }
    for c in &commands {
        if let Command::ReceiveLot { draft } = c {
            let (name, quantity, unit, estimated) =
                db::ingredient_standard::amount(&draft.name, &draft.quantity, &draft.unit)?;
            if estimated {
                diff.push(json!({"section":"规格估算","before":format!("{} {} {}",draft.name,draft.quantity,draft.unit),"after":format!("{} {} {}（按常见包装规格估算）",name,quantity,unit)}));
            }
        }
        if let Command::SetLotExpiry { reason, .. } = c {
            diff.push(json!({"section":"日期依据","before":"","after":reason}));
        }
        if let Command::RecordPurchase {
            ingredient_id,
            quantity,
            unit,
            ..
        } = c
        {
            diff.push(json!({"section":"已购买","before":"","after":format!("{} · {} {}",item_name(&before,&json!(ingredient_id)),quantity,unit)}));
        }
    }
    // Include explicit command details for effects with no visible snapshot difference (e.g. category assignment).
    let operations = commands.iter().map(|c| label(c).to_string()).collect();
    let dangerous = commands.iter().any(destructive)
        || commands.iter().any(|c| {
            if let Command::SaveCategories { kind, entries, .. } = c {
                let key = if kind == "recipe" {
                    "recipeCategories"
                } else {
                    "ingredientCategories"
                };
                before[key].as_array().is_some_and(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .any(|name| !entries.iter().any(|e| e.original.as_deref() == Some(name)))
                })
            } else {
                false
            }
        });
    let id = Uuid::new_v4().to_string();
    let mut guard = store
        .0
        .lock()
        .map_err(|_| fail("AI_FAILED", "提案暂不可用"))?;
    guard.retain(|_, p| p.created.elapsed() < Duration::from_secs(1200));
    if guard.len() >= 32 {
        return Err(fail("AI_FAILED", "待确认提案太多，请重新打开应用"));
    }
    guard.insert(
        id.clone(),
        Proposal {
            created: Instant::now(),
            command,
            request,
            destructive: dangerous,
        },
    );
    Ok(Preview {
        id,
        operations,
        changes: diff,
        destructive: dangerous,
        expected_revision: expected.into(),
    })
}
fn shopping_text(v: &Value) -> String {
    let lines = v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|i| i["hidden"] != true && i["remaining"].as_str().is_some_and(|n| n != "0"))
        .map(|i| {
            format!(
                "{} · 待购 {} {}",
                i["name"].as_str().unwrap_or(""),
                i["remaining"].as_str().unwrap_or(""),
                i["unit"].as_str().unwrap_or("")
            )
        })
        .collect::<Vec<_>>();
    if lines.is_empty() {
        "无需额外采购食材".into()
    } else {
        lines.join("\n")
    }
}

pub fn pending(store: &Proposals, id: Option<&str>) -> Value {
    let mut value = id
        .and_then(|id| {
            store
                .0
                .lock()
                .ok()?
                .get(id)
                .filter(|p| p.created.elapsed() < Duration::from_secs(1200))
                .map(|p| serde_json::to_value(&p.command).unwrap_or(Value::Null))
        })
        .unwrap_or(Value::Null);
    without_media(&mut value);
    value
}

pub fn apply(
    conn: &mut Connection,
    store: &Proposals,
    id: &str,
    confirm_delete: bool,
) -> Result<()> {
    let guard = store
        .0
        .lock()
        .map_err(|_| fail("AI_FAILED", "提案暂不可用"))?;
    let p = guard
        .get(id)
        .filter(|p| p.created.elapsed() < Duration::from_secs(1200))
        .ok_or_else(|| fail("PROPOSAL_EXPIRED", "提案已过期或程序已重启，请重新生成"))?;
    if p.destructive && !confirm_delete {
        return Err(fail("CONFIRM_REQUIRED", "此提案含删除或丢弃，请再次确认"));
    }
    db::execute(conn, &p.request, p.command.clone())
}
pub fn original_recipe(conn: &Connection, id: &str) -> Result<Value> {
    db::recipe_history(conn, id)?
        .as_array()
        .and_then(|a| a.first())
        .cloned()
        .ok_or_else(|| fail("NOT_FOUND", "菜谱不存在"))
}
pub fn image_command(conn: &Connection, id: &str, media: Value) -> Result<Value> {
    let recipe = original_recipe(conn, id)?;
    let snapshot = db::snapshot(conn)?;
    let mut images = std::collections::BTreeMap::new();
    for row in recipe["media"]["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(media["steps"].as_array().into_iter().flatten())
    {
        if let Some(i) = row["sourceStep"].as_u64() {
            images.insert(i, row.clone());
        }
    }
    let ingredients = recipe["requirements"].as_array().unwrap().iter().map(|i|json!({"name":item_name(&snapshot,&i["ingredientId"]),"quantity":i["quantity"],"unit":i["unit"]})).collect::<Vec<_>>();
    Ok(
        json!({"type":"revise_recipe","recipe_id":id,"expected_revision_id":recipe["revisionId"],"draft":{
            "ingredientKinds":recipe["ingredientKinds"],"name":recipe["name"],"category":recipe["category"],"minutes":recipe["minutes"],"servings":recipe["servings"],"subtitle":recipe["subtitle"],"seasoning":recipe["seasoning"],"steps":recipe["steps"],"stepTitles":recipe["stepTitles"],"source":recipe["source"],"textIngredients":recipe["textIngredients"],"ingredients":ingredients,
            "media":{"cover":media.get("cover").filter(|v|!v.is_null()).unwrap_or(&recipe["media"]["cover"]),"steps":images.into_values().collect::<Vec<_>>()}
        }}),
    )
}
pub fn shopping_copy(conn: &Connection, week: &str) -> Result<Value> {
    let shopping = db::shopping::forecast(conn, week)?;
    let mut lines = shopping["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["hidden"] != true && i["remaining"].as_str().is_some_and(|s| s != "0"))
        .map(|i| {
            format!(
                "{} {} {}",
                i["name"].as_str().unwrap_or(""),
                i["remaining"].as_str().unwrap_or(""),
                i["unit"].as_str().unwrap_or("")
            )
        })
        .collect::<Vec<_>>();
    for s in db::seasonings::supplies(conn)?.as_array().unwrap() {
        if s["missing"] == true {
            lines.push(format!(
                "调料：{}（缺少，需补购）",
                s["name"].as_str().unwrap_or("")
            ));
        }
    }
    Ok(
        json!({"title":format!("{} 本周待购清单",week),"text":if lines.is_empty(){"暂无待买项目".into()}else{lines.join("\n")}}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "explicit live model reproduction using synthetic kitchen only"]
    fn live_receipt_reproduction() {
        let conn = seed();
        let local = context(&conn, None).unwrap();
        let messages = json!([{"role":"user","content":"还有一些帮我入库一下：青椒2个，猕猴桃3个，意大利面酱2包，10/21入库。Spaghetti 1包，螺旋意面1包，10/8入库。龙口粉丝一包，10/12入库。类型保质期你来填"}]);
        let route = crate::ai::route(messages, json!([]), local.clone()).unwrap();
        println!(
            "synthetic route: {}",
            json!({"action":route.action,"commands":route.commands})
        );
        assert_eq!(route.action, "operate");
        if route.action == "operate" {
            let store = Proposals::default();
            match prepare(
                &conn,
                &store,
                route.commands,
                local["snapshot"]["dataRevision"].as_str().unwrap(),
                local["weekStart"].as_str().unwrap(),
            ) {
                Ok(_) => println!("proposal valid"),
                Err(error) => panic!("proposal error: {} {}", error.code, error.message),
            }
        }
    }
    #[test]
    fn model_operation_spelling_and_package_units_prepare_as_one_atomic_proposal() {
        let mut conn = seed();
        let before = db::snapshot(&conn).unwrap();
        let store = Proposals::default();
        let commands = vec![
            json!({"operation":"receive_lot","draft":{"name":"Spaghetti","quantity":1,"unit":"包","location":"常温","received":"2026-10-08"}}),
            json!({"operation":"receive_lot","draft":{"name":"意大利面酱","quantity":2,"unit":"包","location":"常温","received":"2026-10-21"}}),
        ];
        let p = preview(&conn, &store, commands).unwrap();
        assert_eq!(db::snapshot(&conn).unwrap(), before);
        apply(&mut conn, &store, &p.id, false).unwrap();
        let after = db::snapshot(&conn).unwrap();
        assert_eq!(
            after["lots"].as_array().unwrap().len(),
            before["lots"].as_array().unwrap().len() + 2
        );
        assert!(after["lots"]
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["quantity"] == "500" && l["unit"] == "g"));
    }
    #[test]
    fn bought_intent_uses_pending_amounts_and_seasoning_flags_without_touching_stock() {
        let mut conn = seed();
        let store = Proposals::default();
        let create = json!({"type":"create_recipe","draft":{"name":"蒜香鸡翅","category":"家常菜","minutes":30,"servings":2,"subtitle":"","seasoning":"","ingredients":[{"name":"蒜末","quantity":"10","unit":"g"},{"name":"鸡翅中","quantity":"6","unit":"个"}],"steps":["烤熟"]}});
        db::execute(
            &mut conn,
            &Uuid::new_v4().to_string(),
            serde_json::from_value(create).unwrap(),
        )
        .unwrap();
        let s = db::snapshot(&conn).unwrap();
        let today = db::shopping::local_today(&conn).unwrap();
        db::execute(&mut conn,&Uuid::new_v4().to_string(),serde_json::from_value(json!({"type":"save_plan","plan_id":null,"expected_version":null,"draft":{"recipe_revision_id":s["recipes"][1]["revisionId"],"custom_title":null,"day":today,"meal":"晚餐","servings":2}})).unwrap()).unwrap();
        let c = context(&conn, None).unwrap();
        let commands =
            purchase_intent(&c, &json!([{"role":"user","content":"蒜和鸡翅都买了"}])).unwrap();
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0]["quantity"], "10");
        assert_eq!(commands[1]["quantity"], "210");
        assert_eq!(commands[1]["unit"], "g");
        let p = preview(&conn, &store, commands).unwrap();
        apply(&mut conn, &store, &p.id, false).unwrap();
        let after = context(&conn, None).unwrap();
        assert!(after["shopping"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["remaining"] == "0"));
        assert_eq!(db::snapshot(&conn).unwrap()["lots"], s["lots"]);
        let rev = revision(&conn);
        db::execute(
            &mut conn,
            &Uuid::new_v4().to_string(),
            Command::SetSeasoning {
                name: "蜂蜜".into(),
                missing: true,
                expected_revision: rev,
            },
        )
        .unwrap();
        let c = context(&conn, None).unwrap();
        let commands = purchase_intent(
            &c,
            &json!([{"role":"user","content":"醋和蜂蜜。已经买了，帮我勾掉"}]),
        )
        .unwrap();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0]["name"], "蜂蜜");
        assert_eq!(commands[0]["missing"], false);
        assert!(
            purchase_intent(&c, &json!([{"role":"user","content":"蒜还没买，鸡翅买了"}])).is_none()
        );
        assert!(purchase_intent(&c, &json!([{"role":"user","content":"鸡翅买了12个"}])).is_none());
        assert!(purchase_intent(&c, &json!([{"role":"user","content":"买了豆腐"}])).is_none());
    }
    #[test]
    fn named_receipt_with_oversized_kitchen_is_local_and_waits_for_confirmation() {
        let mut conn = seed();
        conn.execute("UPDATE app_settings SET value=?1 WHERE key='shopping_memo'", ["旧采购备忘".repeat(20000)]).unwrap();
        assert!(context(&conn, None).unwrap().to_string().len() > 250_000);
        let messages = json!([{"role":"user","content":"昨天入库：苹果、小白菜、鸡蛋、南瓜、口蘑、面条"}]);
        let store = Proposals::default();
        let clarification = receipt_proposal(&conn, &store, &messages, None).unwrap().unwrap();
        assert_eq!(clarification["action"], "none");
        let measured = json!([{"role":"user","content":"2026-10-19入库：橙子3个、芹菜200g"}]);
        let exact = receipt_proposal(&conn, &store, &measured, None).unwrap().unwrap();
        assert_eq!(exact["proposal"]["operations"].as_array().unwrap().len(), 2);
        assert_eq!(exact["proposal"]["changes"][0]["after"], "2026-10-19");
        assert!(db::snapshot(&conn).unwrap()["lots"].as_array().unwrap().is_empty());

        let mut preferences = db::preferences::load(&conn).unwrap();
        preferences.inventory_mode = "rough".into();
        conn.execute("INSERT INTO app_settings(key,value) VALUES('preferences_v1',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value", [serde_json::to_string(&preferences).unwrap()]).unwrap();
        let response = receipt_proposal(&conn, &store, &messages, None).unwrap().unwrap();
        let proposal = &response["proposal"];
        assert_eq!(proposal["operations"].as_array().unwrap().len(), 6);
        assert!(db::snapshot(&conn).unwrap()["lots"].as_array().unwrap().is_empty());
        apply(&mut conn, &store, proposal["id"].as_str().unwrap(), false).unwrap();
        let snapshot = db::snapshot(&conn).unwrap();
        let lots = snapshot["lots"].as_array().unwrap();
        let yesterday: String = conn.query_row(
            "SELECT date('now','localtime','-1 day')", [], |r| r.get(0)
        ).unwrap();
        assert_eq!(proposal["changes"][0]["after"], yesterday);
        assert_eq!(lots.len(), 6);
        assert!(lots.iter().all(|lot| lot["level"] == 1 && lot["received"] == yesterday));
        assert_eq!(receipt_items(&json!([{"role":"user","content":"今天入库：芹菜、橙子两个"}])).map(|(_, items)| items.len()), None);
        assert_eq!(receipt_items(&json!([{"role":"user","content":"今天入库：芹菜、橙子放冷藏"}])).map(|(_, items)| items.len()), None);
    }

    #[test]
    fn large_kitchen_search_and_scoped_reads_share_the_small_chat_index() {
        let conn = seed();
        conn.execute("UPDATE app_settings SET value=?1 WHERE key='shopping_memo'", ["无关旧采购备忘".repeat(40000)]).unwrap();
        assert!(context(&conn, None).unwrap().to_string().len() > 250_000);
        let mut local = routing_context(&conn, None).unwrap();
        assert!(local.to_string().len() < 2_000);
        assert_eq!(local["index"]["recipeNameSample"][0], "库存测试菜");
        assert!(local["snapshot"]["lots"].is_null());
        let msgs = json!([{"role":"user","content":"帮我找一下南瓜的菜谱"}]);
        let search = crate::ai::route_with(msgs, json!([]), local.clone(), |payload| {
            assert!(payload.to_string().len() < 3_000);
            assert!(payload["local"]["toolResults"].as_array().unwrap().is_empty());
            Ok(json!({"action":"search","message":"","query":"南瓜"}))
        }).unwrap();
        assert_eq!(search.action, "search");

        let request = json!({"kind":"recipes","query":"鸡蛋"});
        let lookup = crate::ai::route_with(
            json!([{"role":"user","content":"看看我保存的鸡蛋菜谱"}]), json!([]), local.clone(),
            |_| Ok(json!({"action":"read","message":"","read":request})),
        ).unwrap();
        assert!(read_for_chat(&conn, &json!({"kind":"inventory","query":"鸡蛋"})).unwrap()["items"].as_array().unwrap().is_empty());
        let week = local["weekStart"].as_str().unwrap();
        assert!(read_for_chat(&conn, &json!({"kind":"plans","weekStart":week})).unwrap()["items"].as_array().unwrap().is_empty());
        assert!(read_for_chat(&conn, &json!({"kind":"shopping","weekStart":week})).unwrap()["items"].is_array());
        let result = read_for_chat(&conn, &lookup.read.unwrap()).unwrap();
        let recipe = &result["items"][0];
        assert_eq!(recipe["name"], "库存测试菜");
        let full = read_for_chat(&conn, &json!({"kind":"recipe","id":recipe["id"]})).unwrap();
        assert_eq!(full["steps"][0], "炒熟");
        assert!(full["media"].is_null());
        assert!(full["ingredientNames"].as_object().unwrap().values().any(|v| v == "鸡蛋"));
        push_chat_result(&mut local, request, result);
        let followup = crate::ai::route_with(json!([]), json!([]), local, |payload| {
            assert_eq!(payload["local"]["toolResults"][0]["result"]["items"][0]["name"], "库存测试菜");
            assert!(!payload.to_string().contains("无关旧采购备忘"));
            Ok(json!({"action":"none","message":"库存测试菜"}))
        }).unwrap();
        assert_eq!(followup.message, "库存测试菜");
    }

    #[test]
    fn chat_reads_page_rows_and_keep_tool_history_bounded() {
        let rows = (0..70).map(|i| json!({"id":i,"note":"手记".repeat(100)})).collect::<Vec<_>>();
        let first = page(rows.clone(), 0);
        assert_eq!(first["items"].as_array().unwrap().len(), 30);
        assert_eq!(first["nextOffset"], 30);
        let second = page(rows, 30);
        assert_eq!(second["items"][0]["id"], 30);
        let mut local = json!({"toolResults":[]});
        for i in 0..8 {
            push_chat_result(&mut local, json!({"offset":i}), first.clone());
        }
        assert!(local.to_string().len() <= 64_100);
        assert_eq!(local["toolResults"].as_array().unwrap().last().unwrap()["request"]["offset"], 7);
    }

    fn seed() -> Connection {
        let path =
            std::env::temp_dir().join(format!("chefish-assistant-{}.sqlite3", Uuid::new_v4()));
        let mut conn = db::open(&path).unwrap();
        db::execute(&mut conn,&Uuid::new_v4().to_string(),serde_json::from_value(json!({"type":"create_recipe","draft":{"name":"库存测试菜","category":"家常菜","minutes":15,"servings":2,"subtitle":"原简介","seasoning":"","ingredients":[{"name":"鸡蛋","quantity":"2","unit":"个"}],"textIngredients":[],"steps":["炒熟"],"stepTitles":["炒蛋"]}})).unwrap()).unwrap();
        conn
    }
    fn revision(conn: &Connection) -> String {
        db::snapshot(conn).unwrap()["dataRevision"]
            .as_str()
            .unwrap()
            .into()
    }
    fn preview(conn: &Connection, store: &Proposals, commands: Vec<Value>) -> Result<Preview> {
        let c = context(conn, None)?;
        prepare(
            conn,
            store,
            commands,
            &revision(conn),
            c["weekStart"].as_str().unwrap(),
        )
    }
    #[test]
    fn expiry_proposal_exposes_assumptions_and_only_updates_existing_lot_on_confirmation() {
        let mut conn = seed();
        db::execute(&mut conn, &Uuid::new_v4().to_string(), serde_json::from_value(json!({"type":"receive_lot","draft":{"name":"大蒜","category":"未分类","quantity":"5","unit":"个","location":"冷藏","received":"2026-10-22","expires":null,"precision":"rough"}})).unwrap()).unwrap();
        let before = db::snapshot(&conn).unwrap();
        let lot = &before["lots"][0];
        let store = Proposals::default();
        let reason = "估计：完整未剥皮大蒜、冷藏；预计到期日2026-11-06，非包装有效期";
        let p = preview(&conn, &store, vec![json!({"type":"set_lot_expiry","lot_id":lot["id"],"expected_version":lot["version"],"expires":"2026-11-06","reason":reason})]).unwrap();
        assert!(p
            .changes
            .iter()
            .any(|v| v["section"] == "日期依据" && v["after"] == reason));
        assert_eq!(db::snapshot(&conn).unwrap(), before);
        apply(&mut conn, &store, &p.id, false).unwrap();
        let after = db::snapshot(&conn).unwrap();
        assert_eq!(after["lots"].as_array().unwrap().len(), 1);
        assert_eq!(after["lots"][0]["quantity"], "5");
        assert_eq!(after["lots"][0]["expires"], "2026-11-06");
    }
    #[test]
    fn local_context_and_full_recipe_read_exclude_media_and_expose_real_ids() {
        let conn = seed();
        let c = context(&conn, None).unwrap();
        assert!(c["today"].as_str().unwrap().len() == 10);
        assert!(c["snapshot"]["recipes"][0].get("steps").is_none());
        let id = c["snapshot"]["recipes"][0]["id"].clone();
        let full = read(&conn, json!({"kind":"recipe","id":id})).unwrap();
        assert_eq!(full["steps"][0], "炒熟");
        assert!(full.get("media").is_none());
        assert!(full.get("image").is_none());
        assert!(read(&conn, json!({"kind":"sql","query":"DROP TABLE recipes"})).is_err());
    }
    #[test]
    fn menu_proposal_is_read_only_atomic_and_retry_idempotent() {
        let mut conn = seed();
        let store = Proposals::default();
        let before = db::snapshot(&conn).unwrap();
        let c = context(&conn, None).unwrap();
        let rev = before["recipes"][0]["revisionId"].clone();
        let commands = vec![
            json!({"type":"save_plan","plan_id":null,"expected_version":null,"draft":{"recipe_revision_id":rev,"custom_title":null,"day":c["today"],"meal":"晚餐","servings":2}}),
            json!({"type":"favorite","recipe_id":before["recipes"][0]["id"],"enabled":true}),
        ];
        let p = preview(&conn, &store, commands).unwrap();
        assert_eq!(db::snapshot(&conn).unwrap(), before);
        assert!(p.changes.iter().any(|v| v["section"] == "菜单"));
        apply(&mut conn, &store, &p.id, false).unwrap();
        apply(&mut conn, &store, &p.id, false).unwrap();
        let after = db::snapshot(&conn).unwrap();
        assert_eq!(after["plans"].as_array().unwrap().len(), 1);
        assert_eq!(after["favorites"].as_array().unwrap().len(), 1);
    }
    #[test]
    fn invalid_second_action_and_stale_proposal_do_not_partially_write() {
        let mut conn = seed();
        let store = Proposals::default();
        let before = db::snapshot(&conn).unwrap();
        assert!(preview(
            &conn,
            &store,
            vec![
                json!({"type":"add_category","kind":"recipe","name":"新增分类"}),
                json!({"type":"favorite","recipe_id":"missing","enabled":true})
            ]
        )
        .is_err());
        assert_eq!(db::snapshot(&conn).unwrap(), before);
        let p = preview(
            &conn,
            &store,
            vec![json!({"type":"add_category","kind":"recipe","name":"提案分类"})],
        )
        .unwrap();
        db::execute(
            &mut conn,
            &Uuid::new_v4().to_string(),
            Command::AddCategory {
                kind: "recipe".into(),
                name: "其他操作".into(),
            },
        )
        .unwrap();
        assert_eq!(
            apply(&mut conn, &store, &p.id, false).unwrap_err().code,
            "STALE_REVISION"
        );
        assert!(!db::snapshot(&conn).unwrap()["recipeCategories"]
            .as_array()
            .unwrap()
            .contains(&json!("提案分类")));
    }
    #[test]
    fn deletion_requires_second_confirmation_and_expired_proposals_cannot_execute() {
        let mut conn = seed();
        let store = Proposals::default();
        let id = db::snapshot(&conn).unwrap()["recipes"][0]["id"].clone();
        let p = preview(
            &conn,
            &store,
            vec![json!({"type":"delete_recipe","recipe_id":id})],
        )
        .unwrap();
        assert!(p.destructive);
        assert_eq!(
            apply(&mut conn, &store, &p.id, false).unwrap_err().code,
            "CONFIRM_REQUIRED"
        );
        apply(&mut conn, &store, &p.id, true).unwrap();
        assert!(db::snapshot(&conn).unwrap()["recipes"]
            .as_array()
            .unwrap()
            .is_empty());
        store.0.lock().unwrap().get_mut(&p.id).unwrap().created =
            Instant::now() - Duration::from_secs(1300);
        assert_eq!(
            apply(&mut conn, &store, &p.id, true).unwrap_err().code,
            "PROPOSAL_EXPIRED"
        );
    }
    #[test]
    fn app_operations_inventory_notes_categories_and_shopping_share_validation() {
        let mut conn = seed();
        let store = Proposals::default();
        let c = context(&conn, None).unwrap();
        let id = c["snapshot"]["recipes"][0]["id"].clone();
        let p=preview(&conn,&store,vec![
            json!({"type":"receive_lot","draft":{"name":"鸡蛋","category":"肉禽蛋","quantity":"6","unit":"个","location":"冷藏","received":c["today"],"expires":null,"precision":"exact"}}),
            json!({"type":"create_note","recipe_id":id,"date":c["today"],"note":"下次少放盐"}),
            json!({"type":"save_shopping","line_id":null,"expected_version":null,"draft":{"name":"牛奶","category":"主食调味","quantity":"500","unit":"ml"}}),
            json!({"type":"add_category","kind":"recipe","name":"早餐新分类"}),
            json!({"type":"inspiration","recipe_id":id,"enabled":true})
        ]).unwrap();
        apply(&mut conn, &store, &p.id, false).unwrap();
        let after = db::snapshot(&conn).unwrap();
        assert_eq!(after["lots"].as_array().unwrap().len(), 1);
        assert_eq!(after["logs"][0]["note"], "下次少放盐");
        assert!(
            db::shopping::forecast(&conn, c["weekStart"].as_str().unwrap()).unwrap()["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["name"] == "牛奶")
        );
    }
    #[test]
    fn batch_apply_rolls_back_even_without_preview_and_refuses_nested_batches() {
        let mut conn = seed();
        let before = db::snapshot(&conn).unwrap();
        let revision = revision(&conn);
        let command = Command::Batch {
            expected_revision: revision.clone(),
            commands: vec![
                Command::AddCategory {
                    kind: "recipe".into(),
                    name: "不能留下".into(),
                },
                Command::Favorite {
                    recipe_id: "missing".into(),
                    enabled: true,
                },
            ],
        };
        assert!(db::execute(&mut conn, &Uuid::new_v4().to_string(), command).is_err());
        assert_eq!(before, db::snapshot(&conn).unwrap());
        assert!(preview(
            &conn,
            &Proposals::default(),
            vec![json!({"type":"batch","expected_revision":revision,"commands":[]})]
        )
        .is_err());
    }
    #[test]
    fn cooking_and_undo_use_live_preview_and_keep_stock_exact() {
        let mut conn = seed();
        let store = Proposals::default();
        let c = context(&conn, None).unwrap();
        let p=preview(&conn,&store,vec![json!({"type":"receive_lot","draft":{"name":"鸡蛋","category":"肉禽蛋","quantity":"6","unit":"个","location":"冷藏","received":c["today"],"expires":null,"precision":"exact"}}),json!({"type":"save_plan","plan_id":null,"expected_version":null,"draft":{"recipe_revision_id":c["snapshot"]["recipes"][0]["revisionId"],"custom_title":null,"day":c["today"],"meal":"晚餐","servings":2}})]).unwrap();
        apply(&mut conn, &store, &p.id, false).unwrap();
        let s = db::snapshot(&conn).unwrap();
        let plan = &s["plans"][0];
        let cooking = read(
            &conn,
            json!({"kind":"cooking","id":plan["id"],"servings":2,"date":c["today"]}),
        )
        .unwrap();
        let lot = &s["lots"][0];
        let p=preview(&conn,&store,vec![json!({"type":"complete_cooking","draft":{"plan_id":plan["id"],"expected_version":cooking["planVersion"],"expected_revision":cooking["revision"],"servings":2,"date":c["today"],"note":"火候不错","acknowledged":true,"consumptions":[{"lot_id":lot["id"],"expected_version":lot["version"],"quantity":"2"}]}})]).unwrap();
        assert!(p.changes.iter().any(|v| v["section"] == "库存"));
        apply(&mut conn, &store, &p.id, false).unwrap();
        let s = db::snapshot(&conn).unwrap();
        assert_eq!(s["lots"][0]["quantity"], "4");
        let p=preview(&conn,&store,vec![json!({"type":"undo_cooking","plan_id":s["plans"][0]["id"],"expected_version":s["plans"][0]["version"]})]).unwrap();
        apply(&mut conn, &store, &p.id, false).unwrap();
        assert_eq!(db::snapshot(&conn).unwrap()["lots"][0]["quantity"], "6");
    }
    #[test]
    fn image_only_revision_preserves_recipe_text_and_media_stays_off_model_context() {
        let conn = seed();
        let store = Proposals::default();
        let s = db::snapshot(&conn).unwrap();
        let id = s["recipes"][0]["id"].as_str().unwrap();
        let png="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aH9sAAAAASUVORK5CYII=";
        let cmd = image_command(
            &conn,
            id,
            json!({"cover":png,"steps":[{"sourceStep":1,"image":png}]}),
        )
        .unwrap();
        assert_eq!(cmd["draft"]["steps"], s["recipes"][0]["steps"]);
        let p = preview(&conn, &store, vec![cmd]).unwrap();
        assert!(p
            .changes
            .iter()
            .any(|v| v["after"].as_str().unwrap_or("").contains("步骤原图：1张")));
        assert!(!pending(&store, Some(&p.id)).to_string().contains("base64"));
    }
}
