use super::*;
use rust_decimal::Decimal;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryDraft {
    pub name: String,
    pub category: String,
    pub quantity: String,
    pub unit: String,
    pub location: String,
    pub received: String,
    pub expires: Option<String>,
    pub precision: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InventoryEdit {
    pub quantity: String,
    pub unit: String,
    pub location: String,
    pub received: String,
    pub expires: Option<String>,
    pub precision: String,
    pub category: String,
}
fn decimal(value: &str) -> Result<Decimal> {
    let n =
        Decimal::from_str(value).map_err(|_| error("INVALID_QUANTITY", "数量必须是十进制数字"))?;
    if n < Decimal::ZERO || n > Decimal::from(100000) || n.scale() > 6 {
        return Err(error("INVALID_QUANTITY", "数量须为 0–100000，最多六位小数"));
    }
    Ok(n)
}
fn location(conn: &Connection, name: &str) -> Result<String> {
    conn.query_row(
        "SELECT id FROM storage_locations WHERE name=?1",
        [name],
        |r| r.get(0),
    )
    .optional()?
    .ok_or_else(|| error("INVALID_INPUT", "库位不存在"))
}
struct Lot {
    amount: Decimal,
    location: String,
    version: i64,
}
fn lot(conn: &Connection, id: &str) -> Result<Lot> {
    let (amount, location, version): (String, String, i64) = conn
        .query_row(
            "SELECT amount_decimal,location_id,version FROM inventory_lots WHERE id=?1 AND NOT EXISTS(SELECT 1 FROM app_settings WHERE key='inventory_deleted:'||?1)",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?
        .ok_or_else(|| error("NOT_FOUND", "批次不存在，请刷新"))?;
    Ok(Lot {
        amount: decimal(&amount)?,
        location,
        version,
    })
}
fn event(
    tx: &Transaction,
    lot_id: &str,
    kind: &str,
    before: &Lot,
    after: Decimal,
    target: &str,
    reason: &str,
    reversed: Option<&str>,
) -> Result<()> {
    if reason.chars().count() > 2000 {
        return Err(error("INVALID_INPUT", "说明超过长度限制"));
    }
    let event_id = id();
    tx.execute("INSERT INTO inventory_events(id,lot_id,kind,before_amount,after_amount,before_location,after_location,after_version,reason,reversed_event_id) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)", params![event_id,lot_id,kind,before.amount.normalize().to_string(),after.normalize().to_string(),before.location,target,before.version+1,reason.trim(),reversed])?;
    let unit: String = tx.query_row(
        "SELECT unit FROM inventory_lots WHERE id=?1",
        [lot_id],
        |r| r.get(0),
    )?;
    tx.execute(
        "INSERT INTO app_settings(key,value) VALUES(?1,?2)",
        params![
            format!("inventory_units:{event_id}"),
            json!({"beforeUnit":unit,"afterUnit":unit}).to_string()
        ],
    )?;
    Ok(())
}
fn freeze_event_units(tx: &Transaction, lot_id: &str) -> Result<()> {
    tx.execute("INSERT OR IGNORE INTO app_settings(key,value) SELECT 'inventory_units:'||e.id,json_object('beforeUnit',l.unit,'afterUnit',l.unit) FROM inventory_events e JOIN inventory_lots l ON l.id=e.lot_id WHERE l.id=?1", [lot_id])?;
    Ok(())
}
pub fn receive_batch(tx: &Transaction, draft: InventoryDraft, reason: &str) -> Result<String> {
    text(&draft.name, 120)?;
    let quantity = decimal(&draft.quantity)?;
    if quantity == Decimal::ZERO
        || !["g", "ml", "个", "片", "盒"].contains(&draft.unit.as_str())
        || !["exact", "rough"].contains(&draft.precision.as_str())
    {
        return Err(error("INVALID_INPUT", "请核对数量、单位和精度"));
    }
    if !valid_date(&draft.received)
        || draft
            .expires
            .as_ref()
            .is_some_and(|d| !valid_date(d) || d < &draft.received)
    {
        return Err(error(
            "INVALID_INPUT",
            "请核对购买日期和到期日期；未知到期日可留空",
        ));
    }
    let target = location(tx, &draft.location)?;
    let existing = ingredient_standard::find(tx, &draft.name)?;
    let ingredient = if let Some(existing) = existing {
        existing
    } else {
        let category = ingredient_category::resolve(tx, &draft.name, &draft.category)?;
        let new_id = id();
        tx.execute(
            "INSERT INTO ingredients VALUES(?1,?2,?3)",
            params![new_id, draft.name.trim(), category],
        )?;
        new_id
    };
    let new_id = id();
    let estimate = if draft.expires.is_none() { Some(shelf_life::estimate(tx, &draft.name, &draft.location, &draft.received)?) } else { None };
    let expires = draft.expires.as_deref().or_else(|| estimate.as_ref().map(|e| e.0.as_str()));
    tx.execute(
        "INSERT INTO inventory_lots VALUES(?1,?2,?3,?4,?5,?6,?7,?8,1)",
        params![
            new_id,
            ingredient,
            quantity.normalize().to_string(),
            draft.unit,
            target,
            draft.received,
            expires,
            draft.precision
        ],
    )?;
    if let Some((date,basis)) = estimate { shelf_life::mark_estimated(tx,&new_id,&date,&basis)?; }
    event(
        tx,
        &new_id,
        "receive",
        &Lot {
            amount: Decimal::ZERO,
            location: target.clone(),
            version: 0,
        },
        quantity,
        &target,
        reason,
        None,
    )?;
    Ok(new_id)
}
pub fn edit(tx: &Transaction, lot_id: &str, expected: i64, draft: InventoryEdit) -> Result<()> {
    let before = lot(tx, lot_id)?;
    if before.version != expected {
        return Err(error("STALE_REVISION", "批次已变化，请刷新后再编辑"));
    }
    let quantity = if measurement::rough(tx)? {before.amount} else {decimal(&draft.quantity)?};
    if !["g", "ml", "个", "片", "盒"].contains(&draft.unit.as_str())
        || !["exact", "rough"].contains(&draft.precision.as_str())
    {
        return Err(error("INVALID_INPUT", "请核对单位和数量精度"));
    }
    if !valid_date(&draft.received)
        || draft
            .expires
            .as_ref()
            .is_some_and(|d| !valid_date(d) || d < &draft.received)
    {
        return Err(error("INVALID_INPUT", "请核对购买日期和到期日期"));
    }
    let target = location(tx, &draft.location)?;
    let (ingredient,name,prior):(String,String,String)=tx.query_row("SELECT i.id,i.name,json_object('unit',l.unit,'received',l.received_on,'expires',l.expires_on,'precision',l.precision) FROM inventory_lots l JOIN ingredients i ON i.id=l.ingredient_id WHERE l.id=?1",[lot_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    freeze_event_units(tx, lot_id)?;
    let category = ingredient_category::resolve(tx, &name, &draft.category)?;
    tx.execute("UPDATE inventory_lots SET amount_decimal=?1,unit=?2,location_id=?3,received_on=?4,expires_on=?5,precision=?6,version=version+1 WHERE id=?7",params![quantity.normalize().to_string(),draft.unit,target,draft.received,draft.expires,draft.precision,lot_id])?;
    tx.execute(
        "UPDATE ingredients SET category_id=?1 WHERE id=?2",
        params![category, ingredient],
    )?;
    event(
        tx,
        lot_id,
        "correct",
        &before,
        quantity,
        &target,
        "编辑食材",
        None,
    )?;
    let event_id: String = tx.query_row(
        "SELECT id FROM inventory_events WHERE lot_id=?1 AND after_version=?2",
        params![lot_id, before.version + 1],
        |r| r.get(0),
    )?;
    if !measurement::rough(tx)? && measurement::get(tx,lot_id)?.is_some() {
        measurement::attach(tx,&event_id,lot_id,None)?;
    }
    let old: Value =
        serde_json::from_str(&prior).map_err(|_| error("DATABASE_ERROR", "批次历史无法读取"))?;
    tx.execute(
        "UPDATE app_settings SET value=?1 WHERE key=?2",
        params![
            json!({"beforeUnit":old["unit"],"afterUnit":draft.unit}).to_string(),
            format!("inventory_units:{event_id}")
        ],
    )?;
    tx.execute(
        "INSERT INTO app_settings(key,value) VALUES(?1,?2)",
        params![format!("inventory_properties_before:{event_id}"), prior],
    )?;
    Ok(())
}
pub fn delete(tx: &Transaction, lot_id: &str, expected: i64) -> Result<()> {
    let before = lot(tx, lot_id)?;
    if before.version != expected {
        return Err(error("STALE_REVISION", "批次已变化，请刷新后再删除"));
    }
    tx.execute(
        "UPDATE inventory_lots SET amount_decimal='0',version=version+1 WHERE id=?1",
        [lot_id],
    )?;
    event(
        tx,
        lot_id,
        "discard",
        &before,
        Decimal::ZERO,
        &before.location,
        "删除批次",
        None,
    )?;
    tx.execute(
        "INSERT INTO app_settings(key,value) VALUES(?1,'1')",
        [format!("inventory_deleted:{lot_id}")],
    )?;
    Ok(())
}
pub fn change(
    tx: &Transaction,
    id: &str,
    expected: i64,
    operation: &str,
    quantity: &str,
    target: Option<&str>,
    reason: &str,
) -> Result<()> {
    let before = lot(tx, id)?;
    if before.version != expected {
        return Err(error("STALE_REVISION", "批次已变化，请重新加载后核对数量"));
    }
    if operation != "move" && measurement::get(tx,id)?.is_some() { return Err(error("MEASUREMENT_REQUIRED","该批次按档位记录，请使用拉杆或补填当前数量")); }
    let n = decimal(quantity)?;
    let next = match operation {
        "correct" => n,
        "use" | "discard" => {
            if n == Decimal::ZERO {
                return Err(error("INVALID_QUANTITY", "使用或丢弃数量须大于零"));
            }
            if n > before.amount {
                return Err(error("INSUFFICIENT_STOCK", "本批次剩余量不足，未扣减"));
            }
            before.amount - n
        }
        "move" => before.amount,
        _ => return Err(error("INVALID_INPUT", "未知库存操作")),
    };
    let target = if operation == "move" {
        location(
            tx,
            target.ok_or_else(|| error("INVALID_INPUT", "请选择库位"))?,
        )?
    } else {
        before.location.clone()
    };
    if next == before.amount && target == before.location {
        return Err(error("NO_CHANGE", "数量和库位未变化，无需提交"));
    }
    tx.execute(
        "UPDATE inventory_lots SET amount_decimal=?1,location_id=?2,version=version+1 WHERE id=?3",
        params![next.normalize().to_string(), target, id],
    )?;
    event(tx, id, operation, &before, next, &target, reason, None)
}
pub fn set_expiry(
    tx: &Transaction,
    lot_id: &str,
    expected: i64,
    expires: Option<&str>,
    reason: &str,
) -> Result<()> {
    let before = lot(tx, lot_id)?;
    if before.version != expected {
        return Err(error("STALE_REVISION", "批次已变化，请刷新后重试"));
    }
    text(reason, 2000)?;
    let (received, previous): (String, Option<String>) = tx.query_row(
        "SELECT received_on,expires_on FROM inventory_lots WHERE id=?1",
        [lot_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if expires.is_some_and(|d| !valid_date(d) || d < received.as_str()) {
        return Err(error("INVALID_INPUT", "到期日期须有效且不早于购买日期"));
    }
    if previous.as_deref() == expires {
        return Err(error("NO_CHANGE", "到期日期未变化"));
    }
    tx.execute(
        "UPDATE inventory_lots SET expires_on=?1,version=version+1 WHERE id=?2",
        params![expires, lot_id],
    )?;
    event(
        tx,
        lot_id,
        "correct",
        &before,
        before.amount,
        &before.location,
        reason,
        None,
    )?;
    let event_id: String = tx.query_row(
        "SELECT id FROM inventory_events WHERE lot_id=?1 AND after_version=?2",
        params![lot_id, before.version + 1],
        |r| r.get(0),
    )?;
    // Existing event storage keeps quantity/location; retain the optional expiry for undo too.
    tx.execute(
        "INSERT INTO app_settings(key,value) VALUES(?1,?2)",
        params![
            format!("inventory_expiry_before:{event_id}"),
            serde_json::to_string(&previous).unwrap()
        ],
    )?;
    Ok(())
}
pub fn undo(tx: &Transaction, lot_id: &str, expected: i64) -> Result<()> {
    if lot(tx, lot_id)?.version != expected {
        return Err(error("STALE_REVISION", "食材已变化，请刷新后重试"));
    }
    let event_id: String = tx
        .query_row(
            "SELECT id FROM inventory_events WHERE lot_id=?1 ORDER BY after_version DESC LIMIT 1",
            [lot_id],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| error("NOT_FOUND", "没有可撤销的操作"))?;
    reverse(tx, &event_id, "撤销上次操作")
}
pub fn reverse(tx: &Transaction, event_id: &str, reason: &str) -> Result<()> {
    let cooking: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM cooking_consumptions WHERE event_id=?1)",
        [event_id],
        |r| r.get(0),
    )?;
    if cooking {
        return Err(error(
            "COOKING_EVENT",
            "这次使用属于烹饪记录，请在周菜单撤销整次烹饪",
        ));
    }
    reverse_inner(tx, event_id, reason)
}
pub(super) fn reverse_inner(tx: &Transaction, event_id: &str, reason: &str) -> Result<()> {
    let (lot_id,kind,amount,target,version):(String,String,String,String,i64)=tx.query_row("SELECT lot_id,kind,before_amount,before_location,after_version FROM inventory_events WHERE id=?1",[event_id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).optional()?.ok_or_else(||error("NOT_FOUND","操作记录不存在"))?;
    let before = lot(tx, &lot_id)?;
    freeze_event_units(tx, &lot_id)?;
    let before_unit: String = tx.query_row(
        "SELECT unit FROM inventory_lots WHERE id=?1",
        [&lot_id],
        |r| r.get(0),
    )?;
    if kind == "reverse" || before.version != version {
        return Err(error(
            "STALE_REVISION",
            "只能撤销最后一次操作，请刷新后重试",
        ));
    }
    if kind == "receive" {
        shopping::undo_receipt(tx, &lot_id)?;
    }
    let prior_expiry: Option<String> = tx
        .query_row(
            "SELECT value FROM app_settings WHERE key=?1",
            [format!("inventory_expiry_before:{event_id}")],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(prior) = prior_expiry {
        let expires: Option<String> = serde_json::from_str(&prior)
            .map_err(|_| error("DATABASE_ERROR", "到期日期撤销记录损坏"))?;
        tx.execute(
            "UPDATE inventory_lots SET expires_on=?1 WHERE id=?2",
            params![expires, lot_id],
        )?;
    }
    let properties: Option<String> = tx
        .query_row(
            "SELECT value FROM app_settings WHERE key=?1",
            [format!("inventory_properties_before:{event_id}")],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(properties) = properties {
        let properties: Value = serde_json::from_str(&properties)
            .map_err(|_| error("DATABASE_ERROR", "属性历史无法读取"))?;
        tx.execute("UPDATE inventory_lots SET unit=?1,received_on=?2,expires_on=?3,precision=?4 WHERE id=?5",params![properties["unit"].as_str(),properties["received"].as_str(),properties["expires"].as_str(),properties["precision"].as_str(),lot_id])?;
    }
    let next = decimal(&amount)?;
    tx.execute(
        "UPDATE inventory_lots SET amount_decimal=?1,location_id=?2,version=version+1 WHERE id=?3",
        params![next.normalize().to_string(), target, lot_id],
    )?;
    event(
        tx,
        &lot_id,
        "reverse",
        &before,
        next,
        &target,
        reason,
        Some(event_id),
    )?;
    let after_unit: String = tx.query_row(
        "SELECT unit FROM inventory_lots WHERE id=?1",
        [&lot_id],
        |r| r.get(0),
    )?;
    let prior:Option<(Option<String>,Option<String>)> = tx.query_row("SELECT before_json,after_json FROM inventory_measurement_events WHERE event_id=?1",[event_id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    if let Some((before_json,_)) = prior {
        let v = before_json.as_deref().map(serde_json::from_str::<Value>).transpose().map_err(|_|error("DATABASE_ERROR","库存档位历史无效"))?;
        measurement::write(tx,&lot_id,v.as_ref())?;
    }
    let reversal: String = tx.query_row(
        "SELECT id FROM inventory_events WHERE lot_id=?1 AND after_version=?2",
        params![lot_id, before.version + 1],
        |r| r.get(0),
    )?;
    if let Some((old_before,old_after))=tx.query_row("SELECT before_json,after_json FROM inventory_measurement_events WHERE event_id=?1",[event_id],|r|Ok((r.get::<_,Option<String>>(0)?,r.get::<_,Option<String>>(1)?))).optional()? {
        tx.execute("INSERT INTO inventory_measurement_events VALUES(?1,?2,?3)",params![reversal,old_after,old_before])?;
    }
    tx.execute(
        "UPDATE app_settings SET value=?1 WHERE key=?2",
        params![
            json!({"beforeUnit":before_unit,"afterUnit":after_unit}).to_string(),
            format!("inventory_units:{reversal}")
        ],
    )?;
    Ok(())
}
pub fn set_level(tx: &Transaction, change: &measurement::LevelChange, source: &str) -> Result<String> {
    let before=lot(tx,&change.lot_id)?;
    let stale=if let Some(revision)=&change.expected_stock_revision {measurement::stock_revision(tx,&change.lot_id)? != *revision} else {before.version != change.expected_version};
    if stale {return Err(error("STALE_REVISION","库存档位或数量已变化，请核对后重新确认"));}
    let next=measurement::value(tx,change.level,source)?;
    tx.execute("UPDATE inventory_lots SET version=version+1 WHERE id=?1",[&change.lot_id])?;
    event(tx,&change.lot_id,"correct",&before,before.amount,&before.location,"调整库存档位",None)?;
    let event_id:String=tx.query_row("SELECT id FROM inventory_events WHERE lot_id=?1 AND after_version=?2",params![change.lot_id,before.version+1],|r|r.get(0))?;
    measurement::attach(tx,&event_id,&change.lot_id,Some(next))?;
    Ok(event_id)
}
pub fn lots(conn: &Connection) -> Result<Vec<Value>> {
    let mut stmt=conn.prepare("SELECT l.id,l.ingredient_id,l.amount_decimal,l.unit,s.name,l.received_on,l.expires_on,l.precision,l.version FROM inventory_lots l JOIN storage_locations s ON s.id=l.location_id WHERE NOT EXISTS(SELECT 1 FROM app_settings WHERE key='inventory_deleted:'||l.id) ORDER BY (l.amount_decimal='0'),l.expires_on IS NULL,l.expires_on,l.received_on,l.id")?;
    let rows=stmt.query_map([],|r|Ok(json!({"id":r.get::<_,String>(0)?,"ingredientId":r.get::<_,String>(1)?,"quantity":r.get::<_,String>(2)?,"unit":r.get::<_,String>(3)?,"location":r.get::<_,String>(4)?,"received":r.get::<_,String>(5)?,"expires":r.get::<_,Option<String>>(6)?,"precision":r.get::<_,String>(7)?,"version":r.get::<_,i64>(8)?})))?.collect::<std::result::Result<Vec<_>,_>>()?;
    let mut rows = rows;
    let mut legacy_expiry = false;
    for row in &mut rows {
        let empty=decimal(row["quantity"].as_str().unwrap())?==Decimal::ZERO;
        let measurement = measurement::get(conn,row["id"].as_str().unwrap())?;
        row["stockRevision"] = json!(measurement::stock_revision(conn,row["id"].as_str().unwrap())?);
        row["measurement"] = json!(if measurement.is_some() {"level"} else {"exact"});
        row["level"] = measurement.as_ref().map(|m|m["level"].clone()).unwrap_or(Value::Null);
        row["stockPresent"] = json!(measurement.as_ref().map_or(!empty, |m|m["level"].as_i64().unwrap() >= 0));
        if empty && row["stockPresent"]==true {
            let exhausted:bool=conn.query_row("SELECT coalesce((SELECT kind IN ('use','discard') FROM inventory_events WHERE lot_id=?1 ORDER BY after_version DESC,rowid DESC LIMIT 1),0)",[row["id"].as_str().unwrap()],|r|r.get(0))?;
            if exhausted {row["stockPresent"]=json!(false);row["level"]=json!(-1);}
        }
        if measurement.is_some() { row["quantity"] = json!("0"); }
        row["steward"] = super::steward::metadata(conn, "lot", row["id"].as_str().unwrap())?;
        if row["expires"].is_null() && row["steward"]["expiryOrigin"] == "legacy" {
            legacy_expiry = true;
            let name: String = conn.query_row("SELECT name FROM ingredients WHERE id=?1", [row["ingredientId"].as_str().unwrap()], |r|r.get(0))?;
            let (date,basis)=shelf_life::estimate(conn,&name,row["location"].as_str().unwrap(),row["received"].as_str().unwrap())?;
            row["expires"]=json!(date);
            row["steward"]["estimatedExpires"]=json!(date);
            row["steward"]["expiryBasis"]=json!(basis);
        }
    }
    if legacy_expiry {
        rows.sort_by_key(|r|(r["stockPresent"]==false,r["expires"].is_null(),r["expires"].as_str().unwrap_or("").to_owned(),r["received"].as_str().unwrap_or("").to_owned(),r["id"].as_str().unwrap_or("").to_owned()));
    }
    Ok(rows)
}
pub fn visible_lots(conn:&Connection)->Result<Vec<Value>> {
    let coarse=measurement::rough(conn)?;
    Ok(lots(conn)?.into_iter().filter(|l|!coarse || l["stockPresent"]!=false).collect())
}
pub fn update_snapshot(conn: &Connection, base_revision: &str) -> Result<Value> {
    let revision: String = conn.query_row(
        "SELECT value FROM app_settings WHERE key='data_revision'",
        [],
        |r| r.get(0),
    )?;
    Ok(
        json!({"baseRevision":base_revision,"dataRevision":revision,"lots":visible_lots(conn)?,"inventoryEvents":events(conn)?,"undo":super::undo::status(conn)?}),
    )
}
pub fn events(conn: &Connection) -> Result<Vec<Value>> {
    events_for_lot(conn, None)
}
pub fn events_for_lot(conn: &Connection, lot_id: Option<&str>) -> Result<Vec<Value>> {
    let mut stmt=conn.prepare("SELECT e.id,e.lot_id,e.kind,e.before_amount,e.after_amount,a.name,b.name,e.after_version,e.reason,e.reversed_event_id,e.occurred_at FROM inventory_events e JOIN storage_locations a ON a.id=e.before_location JOIN storage_locations b ON b.id=e.after_location WHERE (?1 IS NULL OR e.lot_id=?1) ORDER BY e.rowid DESC")?;
    let rows=stmt.query_map([lot_id],|r|Ok(json!({"id":r.get::<_,String>(0)?,"lotId":r.get::<_,String>(1)?,"kind":r.get::<_,String>(2)?,"before":r.get::<_,String>(3)?,"after":r.get::<_,String>(4)?,"beforeLocation":r.get::<_,String>(5)?,"afterLocation":r.get::<_,String>(6)?,"afterVersion":r.get::<_,i64>(7)?,"reason":r.get::<_,String>(8)?,"reversedEventId":r.get::<_,Option<String>>(9)?,"occurredAt":r.get::<_,String>(10)?})))?.collect::<std::result::Result<Vec<_>,_>>()?;
    let mut rows = rows;
    let levels_ready=conn.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0))? >= 19;
    for row in &mut rows {
        if !levels_ready {continue;}
        let state:Option<(Option<String>,Option<String>)>=conn.query_row("SELECT before_json,after_json FROM inventory_measurement_events WHERE event_id=?1",[row["id"].as_str().unwrap()],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
        if let Some((before,after))=state {
            row["beforeLevel"]=before.as_deref().and_then(|s|serde_json::from_str::<Value>(s).ok()).map(|v|v["level"].clone()).unwrap_or(Value::Null);
            row["afterLevel"]=after.as_deref().and_then(|s|serde_json::from_str::<Value>(s).ok()).map(|v|v["level"].clone()).unwrap_or(Value::Null);
            row["levelEvent"]=json!(true);
        }
    }

    for row in &mut rows {
        let raw: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key=?1",
                [format!("inventory_units:{}", row["id"].as_str().unwrap())],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(value) = raw.and_then(|v| serde_json::from_str::<Value>(&v).ok()) {
            row["beforeUnit"] = value["beforeUnit"].clone();
            row["afterUnit"] = value["afterUnit"].clone();
        }
    }
    Ok(rows)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn correcting_units_preserves_history_and_can_be_undone() {
        let mut c = open(&temp()).unwrap();
        let mut d = draft();
        d.name = "洋葱".into();
        d.quantity = "1".into();
        d.unit = "g".into();
        execute(&mut c, &id(), Command::ReceiveLot { draft: d.clone() }).unwrap();
        let before = snapshot(&c).unwrap();
        let key = before["lots"][0]["id"].as_str().unwrap();
        execute(
            &mut c,
            &id(),
            Command::EditLot {
                lot_id: key.into(),
                expected_version: 1,
                draft: InventoryEdit {
                    quantity: "1".into(),
                    unit: "个".into(),
                    location: d.location.clone(),
                    received: d.received.clone(),
                    expires: d.expires.clone(),
                    precision: d.precision.clone(),
                    category: d.category.clone(),
                },
            },
        )
        .unwrap();
        let rows = events(&c).unwrap();
        assert_eq!(rows[0]["beforeUnit"], "g");
        assert_eq!(rows[0]["afterUnit"], "个");
        assert_eq!(rows[1]["afterUnit"], "g");
        assert_eq!(lots(&c).unwrap()[0]["unit"], "个");
        execute(
            &mut c,
            &id(),
            Command::UndoInventory {
                lot_id: key.into(),
                expected_version: 2,
            },
        )
        .unwrap();
        assert_eq!(lots(&c).unwrap()[0]["unit"], "g");
        assert_eq!(lots(&c).unwrap()[0]["quantity"], "1");
        assert_eq!(events(&c).unwrap()[0]["beforeUnit"], "个");
        assert_eq!(events(&c).unwrap()[0]["afterUnit"], "g");
    }
    #[test]
    fn inline_update_returns_authoritative_stock_without_recipe_payloads() {
        let mut conn = open(&temp()).unwrap();
        execute(&mut conn, &id(), Command::ReceiveLot { draft: draft() }).unwrap();
        let before = snapshot(&conn).unwrap();
        let lot = &before["lots"][0];
        execute(
            &mut conn,
            &id(),
            Command::ChangeLot {
                lot_id: lot["id"].as_str().unwrap().into(),
                expected_version: 1,
                operation: "correct".into(),
                quantity: "250".into(),
                location: None,
                reason: "".into(),
            },
        )
        .unwrap();
        let delta = update_snapshot(&conn, before["dataRevision"].as_str().unwrap()).unwrap();
        let full = snapshot(&conn).unwrap();
        assert_eq!(delta["lots"], full["lots"]);
        assert_eq!(delta["inventoryEvents"], full["inventoryEvents"]);
        assert_eq!(delta["dataRevision"], full["dataRevision"]);
        assert_eq!(delta["baseRevision"], before["dataRevision"]);
        assert_eq!(delta.as_object().unwrap().len(), 5);
        assert_eq!(delta["lots"][0]["quantity"], "250");
        assert_eq!(delta["lots"][0]["version"], 2);
    }
    #[test]
    fn direct_edit_is_atomic_and_undo_restores_quantity_dates_and_location() {
        let mut conn = open(&temp()).unwrap();
        execute(&mut conn, &id(), Command::ReceiveLot { draft: draft() }).unwrap();
        let original = lots(&conn).unwrap()[0].clone();
        let lot_id = original["id"].as_str().unwrap().to_string();
        let edit = InventoryEdit {
            quantity: "1.25".into(),
            unit: "g".into(),
            location: "冷冻".into(),
            received: "2026-10-01".into(),
            expires: None,
            precision: "rough".into(),
            category: "自动分类".into(),
        };
        execute(
            &mut conn,
            &id(),
            Command::EditLot {
                lot_id: lot_id.clone(),
                expected_version: 1,
                draft: edit.clone(),
            },
        )
        .unwrap();
        let current = lots(&conn).unwrap()[0].clone();
        assert_eq!(current["quantity"], "1.25");
        assert_eq!(current["location"], "冷冻");
        assert_eq!(current["expires"], Value::Null);
        assert_eq!(current["precision"], "rough");
        let before = snapshot(&conn).unwrap();
        assert!(execute(
            &mut conn,
            &id(),
            Command::EditLot {
                lot_id: lot_id.clone(),
                expected_version: 1,
                draft: edit
            }
        )
        .is_err());
        assert_eq!(snapshot(&conn).unwrap(), before);
        execute(
            &mut conn,
            &id(),
            Command::UndoInventory {
                lot_id,
                expected_version: 2,
            },
        )
        .unwrap();
        let restored = lots(&conn).unwrap()[0].clone();
        for key in ["quantity", "location", "received", "expires", "precision"] {
            assert_eq!(restored[key], original[key], "{key}");
        }
    }
    #[test]
    fn deletion_stays_removed_after_restart_and_keeps_history_references() {
        let path = temp();
        let mut conn = open(&path).unwrap();
        execute(&mut conn, &id(), Command::ReceiveLot { draft: draft() }).unwrap();
        let lot = lots(&conn).unwrap()[0].clone();
        let lot_id = lot["id"].as_str().unwrap().to_string();
        let command = Command::DeleteLot {
            lot_id: lot_id.clone(),
            expected_version: 1,
        };
        let request = id();
        execute(&mut conn, &request, command.clone()).unwrap();
        execute(&mut conn, &request, command).unwrap();
        assert!(lots(&conn).unwrap().is_empty());
        assert_eq!(events(&conn).unwrap().len(), 2);
        assert_eq!(
            conn.query_row(
                "SELECT count(*) FROM inventory_lots WHERE id=?1",
                [&lot_id],
                |r| r.get::<_, i64>(0)
            )
            .unwrap(),
            1
        );
        drop(conn);
        let mut conn = open(&path).unwrap();
        assert!(lots(&conn).unwrap().is_empty());
        assert!(execute(
            &mut conn,
            &id(),
            Command::ChangeLot {
                lot_id,
                expected_version: 2,
                operation: "correct".into(),
                quantity: "1".into(),
                location: None,
                reason: "".into()
            }
        )
        .is_err());
    }
    #[test]
    fn automatic_classification_fills_only_unclassified_inventory_and_new_receipts() {
        let mut conn = open(&temp()).unwrap();
        let mut garlic = draft();
        garlic.name = "大蒜".into();
        execute(&mut conn, &id(), Command::ReceiveLot { draft: garlic }).unwrap();
        let mut custom = draft();
        custom.name = "牛肉".into();
        custom.category = "蔬菜菌菇".into();
        ensure_category(&conn, "ingredient", "蔬菜菌菇").unwrap();
        execute(&mut conn, &id(), Command::ReceiveLot { draft: custom }).unwrap();
        let revision = snapshot(&conn).unwrap()["dataRevision"]
            .as_str()
            .unwrap()
            .to_string();
        execute(
            &mut conn,
            &id(),
            Command::ClassifyInventory {
                expected_revision: revision,
            },
        )
        .unwrap();
        let rows = snapshot(&conn).unwrap()["ingredients"].clone();
        assert!(rows
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["name"] == "大蒜" || i["name"] == "牛肉")
            .all(|i| i["category"] == "蔬菜菌菇"));
        let mut fish = draft();
        fish.name = "三文鱼".into();
        fish.category = "自动分类".into();
        execute(&mut conn, &id(), Command::ReceiveLot { draft: fish }).unwrap();
        assert!(snapshot(&conn).unwrap()["ingredients"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["name"] == "三文鱼" && i["category"] == "水产海鲜"));
    }
    fn temp() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("chefish-m2-{}.sqlite3", id()))
    }
    fn draft() -> InventoryDraft {
        InventoryDraft {
            name: "测试豆腐".into(),
            category: "未分类".into(),
            quantity: "0.3".into(),
            unit: "g".into(),
            location: "冷藏".into(),
            received: "2026-10-19".into(),
            expires: None,
            precision: "exact".into(),
        }
    }
    fn change_cmd(lot_id: &str, version: i64, op: &str, n: &str) -> Command {
        Command::ChangeLot {
            lot_id: lot_id.into(),
            expected_version: version,
            operation: op.into(),
            quantity: n.into(),
            location: Some("冷冻".into()),
            reason: "核对实物后记录".into(),
        }
    }
    fn make(conn: &mut Connection) -> String {
        execute(conn, &id(), Command::ReceiveLot { draft: draft() }).unwrap();
        lots(conn).unwrap()[0]["id"].as_str().unwrap().into()
    }
    #[test]
    fn expiry_update_preserves_stock_is_versioned_and_reversible() {
        let mut c = open(&temp()).unwrap();
        let lot_id = make(&mut c);
        let original_expiry=lots(&c).unwrap()[0]["expires"].clone();
        let cmd = |version, expiry: Option<&str>| Command::SetLotExpiry {
            lot_id: lot_id.clone(),
            expected_version: version,
            expires: expiry.map(String::from),
            reason: "估计：完整未剥皮，冷藏；预计复查日期".into(),
        };
        assert!(execute(&mut c, &id(), cmd(1, Some("2026-10-18"))).is_err());
        execute(&mut c, &id(), cmd(1, Some("2026-11-02"))).unwrap();
        let rows = lots(&c).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["quantity"], "0.3");
        assert_eq!(rows[0]["received"], "2026-10-19");
        assert_eq!(rows[0]["expires"], "2026-11-02");
        assert!(execute(&mut c, &id(), cmd(1, None)).is_err());
        execute(
            &mut c,
            &id(),
            Command::UndoInventory {
                lot_id: lot_id.clone(),
                expected_version: 2,
            },
        )
        .unwrap();
        assert_eq!(lots(&c).unwrap()[0]["expires"],original_expiry);
        execute(&mut c, &id(), cmd(3, Some("2026-11-03"))).unwrap();
        execute(&mut c, &id(), cmd(4, None)).unwrap();
        execute(
            &mut c,
            &id(),
            Command::UndoInventory {
                lot_id,
                expected_version: 5,
            },
        )
        .unwrap();
        assert_eq!(lots(&c).unwrap()[0]["expires"], "2026-11-03");
    }
    #[test]
    fn quantity_operations_accept_empty_notes_and_keep_quantity_guards() {
        let mut c = open(&temp()).unwrap();
        let lot_id = make(&mut c);
        for (version, operation, quantity) in [
            (1, "correct", "0.4"),
            (2, "use", "0.1"),
            (3, "discard", "0.3"),
        ] {
            execute(
                &mut c,
                &id(),
                Command::ChangeLot {
                    lot_id: lot_id.clone(),
                    expected_version: version,
                    operation: operation.into(),
                    quantity: quantity.into(),
                    location: None,
                    reason: String::new(),
                },
            )
            .unwrap();
            assert_eq!(events(&c).unwrap()[0]["reason"], "");
        }
        assert_eq!(lots(&c).unwrap()[0]["quantity"], "0");
        let before = snapshot(&c).unwrap();
        for (operation, quantity, reason) in [
            ("discard", "1", "".to_string()),
            ("correct", "1", "x".repeat(2001)),
        ] {
            assert!(execute(
                &mut c,
                &id(),
                Command::ChangeLot {
                    lot_id: lot_id.clone(),
                    expected_version: 4,
                    operation: operation.into(),
                    quantity: quantity.into(),
                    location: None,
                    reason
                }
            )
            .is_err());
            assert_eq!(snapshot(&c).unwrap(), before);
        }
    }
    #[test]
    fn exact_quantities_events_and_restart_are_durable() {
        let path = temp();
        let mut conn = open(&path).unwrap();
        let lot_id = make(&mut conn);
        execute(&mut conn, &id(), change_cmd(&lot_id, 1, "use", "0.1")).unwrap();
        execute(&mut conn, &id(), change_cmd(&lot_id, 2, "discard", "0.1")).unwrap();
        execute(&mut conn, &id(), change_cmd(&lot_id, 3, "move", "0")).unwrap();
        assert_eq!(lots(&conn).unwrap()[0]["quantity"], "0.1");
        assert_eq!(events(&conn).unwrap().len(), 4);
        let before = snapshot(&conn).unwrap();
        drop(conn);
        let conn = open(&path).unwrap();
        assert_eq!(snapshot(&conn).unwrap(), before);
        assert_eq!(lots(&conn).unwrap()[0]["expires"], "2026-10-22");
        assert!(conn
            .execute("UPDATE inventory_events SET reason='edit'", [])
            .is_err());
    }
    #[test]
    fn duplicate_receipts_conflicts_and_insufficient_stock_do_not_write() {
        let mut conn = open(&temp()).unwrap();
        let request = id();
        let command = Command::ReceiveLot { draft: draft() };
        execute(&mut conn, &request, command.clone()).unwrap();
        execute(&mut conn, &request, command).unwrap();
        assert_eq!(lots(&conn).unwrap().len(), 1);
        let lot_id = lots(&conn).unwrap()[0]["id"].as_str().unwrap().to_string();
        let before = snapshot(&conn).unwrap();
        assert_eq!(
            execute(&mut conn, &id(), change_cmd(&lot_id, 0, "use", "0.1"))
                .unwrap_err()
                .code,
            "STALE_REVISION"
        );
        assert_eq!(
            execute(&mut conn, &id(), change_cmd(&lot_id, 1, "use", "0.4"))
                .unwrap_err()
                .code,
            "INSUFFICIENT_STOCK"
        );
        assert_eq!(snapshot(&conn).unwrap(), before);
    }
    #[test]
    fn correction_and_explicit_reverse_preserve_audit_chain() {
        let mut conn = open(&temp()).unwrap();
        let lot_id = make(&mut conn);
        execute(&mut conn, &id(), change_cmd(&lot_id, 1, "correct", "0.6")).unwrap();
        let rows = events(&conn).unwrap();
        let e = rows[0]["id"].as_str().unwrap();
        execute(
            &mut conn,
            &id(),
            Command::ReverseInventoryEvent {
                event_id: e.into(),
                reason: "误录纠正".into(),
            },
        )
        .unwrap();
        assert_eq!(lots(&conn).unwrap()[0]["quantity"], "0.3");
        assert_eq!(events(&conn).unwrap().len(), 3);
        assert!(execute(
            &mut conn,
            &id(),
            Command::ReverseInventoryEvent {
                event_id: e.into(),
                reason: "再点一次".into()
            }
        )
        .is_err());
        assert!(execute(
            &mut conn,
            &id(),
            Command::ReverseInventoryEvent {
                event_id: rows[1]["id"].as_str().unwrap().into(),
                reason: "更早流水".into()
            }
        )
        .is_err());
    }
    #[test]
    fn event_insert_failure_rolls_back_lot_and_new_ingredient() {
        let mut conn = open(&temp()).unwrap();
        conn.execute_batch("CREATE TRIGGER simulate_failure BEFORE INSERT ON inventory_events BEGIN SELECT RAISE(ABORT,'test failure'); END;").unwrap();
        let before = snapshot(&conn).unwrap();
        assert!(execute(&mut conn, &id(), Command::ReceiveLot { draft: draft() }).is_err());
        assert_eq!(before, snapshot(&conn).unwrap());
    }
    #[test]
    fn migration_from_v1_preserves_recipes_and_takes_backup() {
        let path = temp();
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(include_str!("../../migrations/0001_recipes.sql"))
            .unwrap();
        conn.execute(
            "INSERT INTO categories VALUES('original','recipe','保留分类')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO recipes(id,category_id) VALUES('original-recipe','original')",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO schema_migrations(version) VALUES(1)", [])
            .unwrap();
        conn.pragma_update(None, "user_version", 1).unwrap();
        drop(conn);
        let conn = open(&path).unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT category_id FROM recipes WHERE id='original-recipe'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "original"
        );
        assert_eq!(
            conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            crate::db::CURRENT_SCHEMA
        );
        let prefix = path.file_stem().unwrap().to_str().unwrap();
        assert!(std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e
                .file_name()
                .to_string_lossy()
                .starts_with(&format!("{prefix}.pre-v2-"))));
    }
    #[test]
    fn multiple_lots_sort_fefo_and_changes_only_touch_selected_batch() {
        let mut conn = open(&temp()).unwrap();
        for expiry in [None, Some("2026-10-21"), Some("2026-10-20")] {
            let mut d = draft();
            d.expires = expiry.map(String::from);
            execute(&mut conn, &id(), Command::ReceiveLot { draft: d }).unwrap();
        }
        let rows = lots(&conn).unwrap();
        assert_eq!(rows[0]["expires"], "2026-10-20");
        assert_eq!(rows[1]["expires"], "2026-10-21");
        assert_eq!(rows[2]["expires"], "2026-10-22");
        execute(
            &mut conn,
            &id(),
            change_cmd(rows[0]["id"].as_str().unwrap(), 1, "use", "0.1"),
        )
        .unwrap();
        let changed = lots(&conn).unwrap();
        assert_eq!(changed[0]["quantity"], "0.2");
        assert_eq!(changed[1]["quantity"], "0.3");
        assert_eq!(changed[2]["quantity"], "0.3");
        assert_eq!(
            snapshot(&conn).unwrap()["ingredients"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }
    #[test]
    fn invalid_receipt_fields_leave_no_partial_data() {
        let mut conn = open(&temp()).unwrap();
        let before = snapshot(&conn).unwrap();
        for quantity in ["0", "-1", "NaN", "0.0000001", "100001"] {
            let mut d = draft();
            d.quantity = quantity.into();
            assert!(execute(&mut conn, &id(), Command::ReceiveLot { draft: d }).is_err());
            assert_eq!(snapshot(&conn).unwrap(), before);
        }
        let mut d = draft();
        d.expires = Some("2026-10-18".into());
        assert!(execute(&mut conn, &id(), Command::ReceiveLot { draft: d }).is_err());
        assert_eq!(snapshot(&conn).unwrap(), before);
    }
    #[test]
    fn undo_last_action_needs_no_reason_and_cannot_repeat() {
        let mut conn = open(&temp()).unwrap();
        let lot_id = make(&mut conn);
        execute(&mut conn, &id(), change_cmd(&lot_id, 1, "use", "0.1")).unwrap();
        let request = id();
        let command = Command::UndoInventory {
            lot_id: lot_id.clone(),
            expected_version: 2,
        };
        execute(&mut conn, &request, command.clone()).unwrap();
        execute(&mut conn, &request, command).unwrap();
        assert_eq!(lots(&conn).unwrap()[0]["quantity"], "0.3");
        assert_eq!(events(&conn).unwrap().len(), 3);
        assert!(execute(
            &mut conn,
            &id(),
            Command::UndoInventory {
                lot_id,
                expected_version: 3
            }
        )
        .is_err());
    }
    #[test]
    fn empty_lot_is_sorted_after_available_lots() {
        let mut conn = open(&temp()).unwrap();
        let first = make(&mut conn);
        make(&mut conn);
        execute(&mut conn, &id(), change_cmd(&first, 1, "use", "0.3")).unwrap();
        let rows = lots(&conn).unwrap();
        assert_eq!(rows[0]["quantity"], "0.3");
        assert_eq!(rows[1]["id"], first);
        assert_eq!(rows[1]["quantity"], "0");
    }
}
