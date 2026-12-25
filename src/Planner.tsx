import { stockLevelText } from "./domain/stock";
import { inspirationForWeek } from "./domain/weeklyInspiration";
import {
  enabledWeekMeals,
  sortMeals,
  suggestedMeals,
} from "./domain/weekMeals";
import { CarouselButtons, useHorizontalCarousel } from "./HorizontalCarousel";
import { useNavigation } from "./navigation";
import { CookingForm } from "./Cooking";
import { shoppingPending } from "./domain/shopping";
import { useState, useRef, useEffect } from "react";
import {
  DndContext,
  pointerWithin,
  rectIntersection,
  DragOverlay,
  PointerSensor,
  KeyboardSensor,
  useSensor,
  useSensors,
  useDraggable,
  useDroppable,
  type DragEndEvent,
} from "@dnd-kit/core";
import {
  Plus,
  Check,
  GripVertical,
  ChevronLeft,
  ChevronRight,
  CalendarDays,
  X,
  ArrowRight,
  Search,
  SlidersHorizontal,
  Utensils,
} from "lucide-react";
import {
  weekDays,
  weekOf,
  shiftDate,
  weekLabel,
  validDate,
  MEALS,
  putMeal,
  recipeForPlan,
  needs,
  amount,
  type PlannedMeal,
  type MealTime,
} from "./model";
import { useDemo } from "./store";
import { Badge, Food, Modal, Empty } from "./components";
function DragRecipe({
  id,
  children,
  disabled = false,
}: {
  id: string;
  children: React.ReactNode;
  disabled?: boolean;
}) {
  const { busy } = useDemo();
  const { attributes, listeners, setNodeRef, isDragging } = useDraggable({
    disabled: busy || disabled,
    id,
  });
  return (
    <div
      ref={setNodeRef}
      {...attributes}
      {...listeners}
      className={`draggable ${isDragging ? "dragging" : ""}`}
    >
      {children}
    </div>
  );
}
function Slot({
  day,
  meal,
  children,
  onAdd,
}: {
  day: string;
  meal: MealTime;
  children: React.ReactNode;
  onAdd: () => void;
}) {
  const id = `${day}|${meal}`;
  const { setNodeRef, isOver } = useDroppable({ id });
  return (
    <div
      ref={setNodeRef}
      className={`meal-slot ${isOver ? "over" : ""}`}
      data-slot={id}
    >
      {children ?? (
        <button
          className="slot-add"
          onClick={onAdd}
          aria-label={`安排${day.slice(5)}${meal}`}
        >
          <Plus size={17} />
          <span>安排{meal}</span>
        </button>
      )}
    </div>
  );
}
export function PlanForm({
  onClose,
  initial,
  recipeId,
  day,
  meal,
  servings: chosenServings,
}: {
  onClose: () => void;
  initial?: PlannedMeal;
  recipeId?: string;
  day?: string;
  meal?: MealTime;
  servings?: number;
}) {
  const { state, mutate, persistent, busy, weekStart, today, preferences } =
    useDemo();
  const { navigate } = useNavigation();
  const [customName, setCustomName] = useState(initial?.customTitle ?? "");
  const [recipe, setRecipe] = useState(
    (initial?.customTitle ? "__custom" : initial?.recipeId) ??
      recipeId ??
      state.recipes[0]?.id ??
      "__custom",
  );
  const [date, setDate] = useState(
    initial?.day ?? day ?? (weekStart === weekOf(today) ? today : weekStart),
  );
  const days = weekDays(weekOf(date));
  const [selectedMeal, setMeal] = useState<MealTime>(
    initial?.meal ?? meal ?? "晚餐",
  );
  const mealOptions = sortMeals([
    ...new Set([
      ...MEALS,
      ...enabledWeekMeals(state, weekOf(date)),
      ...(initial && initial.day === date ? [initial.meal] : []),
    ]),
  ]);
  const time = mealOptions.includes(selectedMeal) ? selectedMeal : "晚餐";
  const [servings, setServings] = useState(
    initial?.servings ?? chosenServings ?? preferences.defaultServings,
  );
  if (initial?.cooking)
    return (
      <Modal title="烹饪记录" onClose={onClose}>
        <div className="form-stack">
          <h3>{recipeForPlan(state, initial).name}</h3>
          {recipe !== "__custom" && (
            <button
              className="text-button"
              onClick={() => {
                onClose();
                navigate("recipes", recipe);
              }}
            >
              查看对应菜谱 ↗
            </button>
          )}
          <p>
            {initial.cooking.date} · {initial.cooking.servings} 人份
          </p>
          <p>{initial.cooking.note || "未填写心得"}</p>
          {initial.cooking.record && (
            <section>
              <h3>烹饪记录</h3>
              <p className="cooking-record-text">{initial.cooking.record}</p>
            </section>
          )}
          <section>
            <h3>实际消耗</h3>
            {initial.cooking.consumptions?.length ? (
              initial.cooking.consumptions.map((c, i) => (
                <p key={i}>
                  {c.name} ·{" "}
                  {c.stockLevel != null
                    ? stockLevelText(c.stockLevel)
                    : `${c.quantity} ${c.unit}`}
                </p>
              ))
            ) : (
              <p className="hint">未记录库存扣减</p>
            )}
          </section>
          <p className="hint">
            撤销会恢复本次扣减的所有批次。批次后续有其他操作时，请先核对并撤销后续操作。
          </p>
          <button
            disabled={busy}
            onClick={async () => {
              if (
                await mutate(
                  {
                    type: "undo_cooking",
                    plan_id: initial.id,
                    expected_version: initial.version ?? 1,
                  },
                  (s) => s,
                  "已撤销烹饪，库存已恢复",
                )
              )
                onClose();
            }}
          >
            撤销本次烹饪
          </button>
        </div>
      </Modal>
    );
  return (
    <Modal title={initial ? "编辑这餐" : "安排一餐"} onClose={onClose}>
      {recipe !== "__custom" && (
        <button
          className="text-button plan-recipe-link"
          type="button"
          onClick={() => {
            onClose();
            navigate("recipes", recipe);
          }}
        >
          查看对应菜谱 ↗
        </button>
      )}
      <form
        onSubmit={async (e) => {
          e.preventDefault();
          const saved = await mutate(
            {
              type: "save_plan",
              plan_id: initial?.id ?? null,
              expected_version: initial?.version ?? null,
              draft: {
                recipe_revision_id:
                  recipe === "__custom"
                    ? null
                    : ((recipe === initial?.recipeId
                        ? initial.recipeRevisionId
                        : undefined) ??
                      state.recipes.find((r) => r.id === recipe)?.revisionId ??
                      null),
                custom_title: recipe === "__custom" ? customName.trim() : null,
                day: date,
                meal: time,
                servings,
              },
            },
            (s) => {
              if (recipe !== "__custom")
                return putMeal(s, recipe, date, time, servings, initial?.id);
              const id = crypto.randomUUID();
              if (!customName.trim()) return s;
              const next = {
                ...s,
                recipes: [
                  ...s.recipes,
                  {
                    id,
                    name: customName.trim(),
                    subtitle: "临时配餐 · 食材用量待补充",
                    category: "未分类",
                    minutes: 20,
                    servings,
                    image: "placeholder",
                    requirements: [],
                    seasoning: "",
                    steps: ["尚未记录烹饪步骤。"],
                  },
                ],
                recipeCategories: [
                  ...new Set([...s.recipeCategories, "未分类"]),
                ],
              };
              return putMeal(next, id, date, time, servings, initial?.id);
            },
            "菜单已更新；库存未扣减",
          );
          if (saved) onClose();
        }}
        className="form-stack"
      >
        <label>
          选择菜谱
          <select
            aria-label="选择菜谱"
            value={recipe}
            onChange={(e) => setRecipe(e.target.value)}
          >
            <option value="__custom">临时添加一道菜…</option>
            {initial?.recipeSnapshot &&
              !state.recipes.some((r) => r.id === initial.recipeId) && (
                <option value={initial.recipeId}>
                  {initial.recipeSnapshot.name}（已安排版本）
                </option>
              )}
            {state.recipes.map((r) => (
              <option value={r.id} key={r.id}>
                {initial?.recipeId === r.id && initial.recipeSnapshot
                  ? `${initial.recipeSnapshot.name}（已安排版本）`
                  : r.name}
              </option>
            ))}
          </select>
        </label>
        {recipe === "__custom" && (
          <label>
            菜名
            <input
              aria-label="菜名"
              required
              maxLength={120}
              value={customName}
              onChange={(e) => setCustomName(e.target.value)}
            />
            <small>
              {persistent
                ? "仅加入菜单，不创建菜谱；暂不生成精确食材需求。"
                : "将加入菜谱库；未录入用量，暂不生成采购需求。"}
            </small>
          </label>
        )}
        <label>
          跳转配餐周
          <input
            aria-label="跳转配餐周"
            type="date"
            min="1900-01-01"
            max="2100-12-24"
            value={date}
            onChange={(e) => {
              if (validDate(e.target.value)) setDate(e.target.value);
            }}
          />
        </label>
        <div className="form-row">
          <label>
            日期
            <select
              aria-label="日期"
              value={date}
              onChange={(e) => setDate(e.target.value)}
            >
              {days.map((d, i) => (
                <option key={d} value={d}>
                  {d.slice(5)} 周{"一二三四五六日"[i]}
                </option>
              ))}
            </select>
          </label>
          <label>
            餐次
            <select
              aria-label="餐次"
              value={time}
              onChange={(e) => setMeal(e.target.value)}
            >
              {mealOptions.map((m) => (
                <option key={m}>{m}</option>
              ))}
            </select>
          </label>
        </div>
        <label>
          用餐人数
          <input
            type="number"
            min="1"
            max="12"
            required
            value={servings}
            onChange={(e) => setServings(Number(e.target.value))}
          />
        </label>
        <p className="hint">
          同一餐可安排多道菜，新增和移动均保留其他菜。可从完整菜谱库选择，或临时输入菜名；安排不会消耗库存。
        </p>
        <button className="primary" type="submit" disabled={busy}>
          确认安排
        </button>
        {initial && (
          <button
            type="button"
            className="danger"
            disabled={busy}
            onClick={async () => {
              const saved = await mutate(
                {
                  type: "remove_plan",
                  plan_id: initial.id,
                  expected_version: initial.version ?? 1,
                },
                (s) => ({
                  ...s,
                  plans: s.plans.filter((p) => p.id !== initial.id),
                }),
                "已移除这道菜；库存未扣减",
              );
              if (saved) onClose();
            }}
          >
            移除这道菜
          </button>
        )}
      </form>
    </Modal>
  );
}
function WeekMealSettings({
  weekStart,
  onClose,
}: {
  weekStart: string;
  onClose: () => void;
}) {
  const { state, mutate, busy } = useDemo();
  const [name, setName] = useState("");
  const weeks = state.weekMeals ?? {};
  const names = sortMeals([
    ...new Set([
      ...suggestedMeals,
      ...Object.values(weeks).flatMap(Object.keys),
    ]),
  ]);
  const customName = name.trim();
  const validName =
    customName &&
    !customName.includes("|") &&
    !MEALS.some((meal) => meal === customName) &&
    !names.includes(customName);

  function setEnabled(meal: string, enabled: boolean) {
    return mutate(
      { type: "set_week_meal", week_start: weekStart, name: meal, enabled },
      (s) => ({
        ...s,
        weekMeals: {
          ...s.weekMeals,
          [weekStart]: { ...s.weekMeals?.[weekStart], [meal]: enabled },
        },
      }),
      enabled ? "已开启餐次" : "已隐藏餐次，已排菜单保留",
    );
  }

  return (
    <Modal title="每周餐次" className="week-meal-dialog" onClose={onClose}>
      <div className="form-stack">
        <p>{weekLabel(weekStart)}</p>
        <p className="hint">
          这里的开关只对所选周生效。隐藏餐次会保留已安排的菜和采购需求。
        </p>
        <div className="week-meal-options">
          {names.map((meal) => (
            <label key={meal} className="week-meal-option">
              <span>{meal}</span>
              <input
                type="checkbox"
                checked={weeks[weekStart]?.[meal] === true}
                disabled={busy}
                onChange={(e) => void setEnabled(meal, e.target.checked)}
              />
            </label>
          ))}
        </div>
        <form
          className="form-stack"
          onSubmit={async (event) => {
            event.preventDefault();
            if (validName && (await setEnabled(customName, true))) setName("");
          }}
        >
          <label>
            自定义餐次名称
            <input
              maxLength={12}
              placeholder="例如：早午餐"
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </label>
          {customName && !validName && (
            <small className="hint">请输入新名称，不能包含竖线。</small>
          )}
          <button className="primary" disabled={busy || !validName}>
            添加并开启
          </button>
        </form>
      </div>
    </Modal>
  );
}

export default function Planner({ goShopping }: { goShopping: () => void }) {
  const {
    state,
    mutate,
    busy,
    weekStart,
    setWeekStart,
    today,
    persistent,
    forecast,
    forecastError,
    preferences,
  } = useDemo();
  const visibleMeals = sortMeals([
    ...MEALS.filter(
      (m) =>
        ({
          早餐: preferences.showBreakfast,
          午餐: preferences.showLunch,
          晚餐: preferences.showDinner,
        })[m],
    ),
    ...enabledWeekMeals(state, weekStart),
  ]);
  const [showMealSettings, setShowMealSettings] = useState(false);
  const mealDescriptions: Record<string, [string, string]> = {
    早餐: ["☀", "开启新一天"],
    午餐: ["◒", "认真吃午饭"],
    晚餐: ["☾", "今晚吃点好"],
  };
  const [pendingDrop, setPendingDrop] = useState<PlannedMeal | null>(null);
  const displayPlans = pendingDrop
    ? [...state.plans.filter((p) => p.id !== pendingDrop.id), pendingDrop]
    : state.plans;
  const [query, setQuery] = useState("");
  const [cookingPlan, setCookingPlan] = useState<PlannedMeal | null>(null);
  const [form, setForm] = useState<{
    initial?: PlannedMeal;
    recipeId?: string;
    day?: string;
    meal?: MealTime;
  } | null>(null);
  const [active, setActive] = useState<string | null>(null);
  const pointerDrop = useRef<string | null | undefined>(undefined);
  useEffect(() => {
    // A fast pointer release can precede dnd-kit's rendered collision state.
    // Resolve the actual release position; keyboard drops keep its collision result.
    const released = (event: PointerEvent) => {
      const element = document.elementFromPoint(event.clientX, event.clientY);
      pointerDrop.current =
        element?.closest<HTMLElement>("[data-slot]")?.dataset.slot ?? null;
    };
    window.addEventListener("pointerup", released, true);
    return () => window.removeEventListener("pointerup", released, true);
  }, []);
  const poolRecipes = state.recipes.filter(
    (r) =>
      inspirationForWeek(state, weekStart).includes(r.id) &&
      r.name.includes(query),
  );
  const poolSignature = poolRecipes.map((r) => r.id).join("|");
  const carousel = useHorizontalCarousel(poolSignature);
  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: 6 } }),
    useSensor(KeyboardSensor),
  );
  const days = weekDays(weekStart);
  const shopping = needs(state, weekStart).filter((n) => n.toBuy > 0);
  async function commit(
    recipe: string,
    day: string,
    meal: MealTime,
    move?: PlannedMeal,
  ) {
    setPendingDrop({
      ...(move ?? {
        id: `pending-${crypto.randomUUID()}`,
        recipeId: recipe,
        recipeSnapshot: state.recipes.find((r) => r.id === recipe),
        servings: preferences.defaultServings,
      }),
      day,
      meal,
    });
    try {
      await mutate(
        {
          type: "save_plan",
          plan_id: move?.id ?? null,
          expected_version: move?.version ?? null,
          draft: {
            recipe_revision_id:
              move?.recipeRevisionId ??
              state.recipes.find((r) => r.id === recipe)?.revisionId ??
              null,
            custom_title: move?.customTitle ?? null,
            day,
            meal,
            servings: move?.servings ?? preferences.defaultServings,
          },
        },
        (s) =>
          putMeal(
            s,
            recipe,
            day,
            meal,
            move?.servings ?? preferences.defaultServings,
            move?.id,
          ),
        "配餐已更新；库存未扣减",
      );
    } finally {
      setPendingDrop(null);
    }
  }
  function dropped(e: DragEndEvent) {
    setActive(null);
    const target =
      pointerDrop.current === undefined ? e.over?.id : pointerDrop.current;
    pointerDrop.current = undefined;
    if (!target || busy) return;
    const [day, time] = String(target).split("|");
    const move = state.plans.find((p) => `plan:${p.id}` === e.active.id);
    const recipe = move?.recipeId ?? String(e.active.id).replace("recipe:", "");
    if (move?.day === day && move.meal === time) return;
    void commit(recipe, day, time as MealTime, move);
  }
  return (
    <>
      <div className="page-heading planner-heading">
        <div>
          <h1>
            每周菜单<span className="heading-dot">.</span>
          </h1>
          <p>把喜欢的菜，安排进这一周。</p>
        </div>
        <div className="planner-heading-actions">
          <div className="week-toolbar">
            <div className="inline">
              <button
                className="round-button"
                aria-label="上一周"
                disabled={weekStart <= "1900-01-08"}
                onClick={() => setWeekStart(shiftDate(weekStart, -7))}
              >
                <ChevronLeft size={17} />
              </button>
              <CalendarDays size={19} />
              <strong>{weekLabel(weekStart)}</strong>
              <Badge tone="warm">
                {weekStart === weekOf(today)
                  ? "本周"
                  : weekStart < weekOf(today)
                    ? "回看"
                    : "提前规划"}
              </Badge>
              <button
                className="round-button"
                aria-label="下一周"
                disabled={weekStart >= "2100-12-20"}
                onClick={() => setWeekStart(shiftDate(weekStart, 7))}
              >
                <ChevronRight size={17} />
              </button>
            </div>
            <div className="inline week-controls">
              <button
                onClick={() => setWeekStart(weekOf(today))}
                disabled={weekStart === weekOf(today)}
              >
                返回本周
              </button>
              <label className="sr-only" htmlFor="week-jump">
                查看指定周
              </label>
              <input
                id="week-jump"
                aria-label="查看指定周"
                type="date"
                min="1900-01-01"
                max="2100-12-24"
                value={weekStart}
                onChange={(e) => {
                  if (validDate(e.target.value))
                    setWeekStart(weekOf(e.target.value));
                }}
              />
            </div>
          </div>
          <div className="inline">
            <button
              type="button"
              className="planner-meal-settings"
              onClick={() => setShowMealSettings(true)}
            >
              <SlidersHorizontal size={16} />
              餐次设置
            </button>
            <button
              className="planner-add-meal"
              disabled={busy}
              onClick={() => setForm({})}
            >
              <Plus size={16} />
              安排一餐
            </button>
          </div>
        </div>
      </div>
      <DndContext
        collisionDetection={(args) =>
          args.pointerCoordinates ? pointerWithin(args) : rectIntersection(args)
        }
        sensors={sensors}
        onDragStart={(e) => {
          pointerDrop.current = undefined;
          setActive(String(e.active.id));
        }}
        onDragCancel={() => setActive(null)}
        onDragEnd={dropped}
        accessibility={{
          screenReaderInstructions: {
            draggable:
              "按空格开始拖动，方向键移动，空格放置，Escape 取消。也可使用安排按钮选择日期。",
          },
        }}
      >
        <section className="recipe-pool panel">
          <div className="section-heading">
            <div>
              <h2>
                {weekStart === weekOf(today)
                  ? "本周的灵感菜谱"
                  : weekStart === shiftDate(weekOf(today), 7)
                    ? "下周的灵感菜谱"
                    : "该周的灵感菜谱"}
              </h2>
            </div>
            <div className="pool-tools">
              <div className="search compact">
                <Search size={16} />
                <input
                  aria-label="搜索候选菜谱"
                  placeholder="找一道菜…"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                />
              </div>
              <CarouselButtons carousel={carousel} label="灵感菜谱" />
            </div>
          </div>
          <div
            className="pool-row"
            ref={carousel.ref}
            onScroll={carousel.measure}
          >
            {poolRecipes.map((r) => (
              <article className="pool-card" key={r.id}>
                <DragRecipe id={`recipe:${r.id}`}>
                  <Food image={r.image} name={r.name} />
                  <div>
                    <strong>{r.name}</strong>
                    <small>
                      {r.minutes} 分钟 · {r.servings} 人份
                    </small>
                  </div>
                  <GripVertical size={15} />
                </DragRecipe>
              </article>
            ))}
            {poolRecipes.length === 0 && (
              <p className="hint">
                暂无匹配的周灵感，可从「我的菜谱」加入，或直接安排一餐。
              </p>
            )}
          </div>
        </section>
        <div
          className="calendar-scroll"
          tabIndex={0}
          aria-label="七日菜单，可横向滚动"
        >
          <div className="calendar">
            <div className="calendar-corner">餐次 / 日期</div>
            {days.map((d, i) => (
              <div className={`day-head ${d === today ? "today" : ""}`} key={d}>
                <strong>{d.slice(8)}</strong>
                <span className="day-caption">
                  <span>
                    {Number(d.slice(5, 7))} 月 · 周{"一二三四五六日"[i]}
                  </span>
                  {d === today && (
                    <span className="today-label">
                      {persistent ? "今天" : "演示今天"}
                    </span>
                  )}
                </span>
              </div>
            ))}
            {visibleMeals.map((m) => (
              <div className="calendar-row" key={m}>
                <div className="meal-label">
                  <span>
                    {mealDescriptions[m]?.[0] ?? <Utensils size={20} />}
                  </span>
                  <strong>{m}</strong>
                  {mealDescriptions[m] && (
                    <small>{mealDescriptions[m][1]}</small>
                  )}
                </div>
                {days.map((d) => {
                  const plans = displayPlans.filter(
                    (p) => p.day === d && p.meal === m,
                  );
                  return (
                    <Slot
                      key={d}
                      day={d}
                      meal={m}
                      onAdd={() => setForm({ day: d, meal: m })}
                    >
                      {plans.length ? (
                        <>
                          {plans.map((plan) => {
                            const recipe = recipeForPlan(state, plan);
                            return (
                              <article
                                className="planned-card"
                                aria-busy={pendingDrop?.id === plan.id}
                                key={plan.id}
                                aria-label={`${d}${m} · ${recipe.name}`}
                                title="右键编辑 · 拖动移动"
                                onContextMenu={(event) => {
                                  event.preventDefault();
                                  if (!busy) setForm({ initial: plan });
                                }}
                                onKeyDown={(event) => {
                                  if (
                                    event.key === "ContextMenu" ||
                                    (event.shiftKey && event.key === "F10")
                                  ) {
                                    event.preventDefault();
                                    event.stopPropagation();
                                    if (!busy) setForm({ initial: plan });
                                  }
                                }}
                              >
                                <DragRecipe
                                  id={`plan:${plan.id}`}
                                  disabled={!!plan.cooking}
                                >
                                  <Food
                                    image={recipe.image}
                                    name={recipe.name}
                                  />
                                  <strong>{recipe.name}</strong>
                                  <small>
                                    {recipe.minutes
                                      ? `${recipe.minutes} 分钟 · `
                                      : ""}
                                    {plan.servings} 人份
                                  </small>
                                </DragRecipe>
                                {persistent &&
                                  (plan.cooking || plan.day <= today) && (
                                    <button
                                      className={`plan-complete${plan.cooking ? " completed" : ""}`}
                                      title={
                                        plan.cooking
                                          ? "查看烹饪记录"
                                          : "完成烹饪"
                                      }
                                      aria-label={
                                        plan.cooking
                                          ? "查看烹饪记录"
                                          : "完成烹饪"
                                      }
                                      disabled={busy}
                                      onClick={() =>
                                        plan.cooking
                                          ? setForm({ initial: plan })
                                          : setCookingPlan(plan)
                                      }
                                    >
                                      <Check size={15} />
                                    </button>
                                  )}
                                <button
                                  className="plan-remove"
                                  title="移除这道菜"
                                  aria-label={`移除${d}${m}`}
                                  onClick={() =>
                                    void mutate(
                                      {
                                        type: "remove_plan",
                                        plan_id: plan.id,
                                        expected_version: plan.version ?? 1,
                                      },
                                      (s) => ({
                                        ...s,
                                        plans: s.plans.filter(
                                          (p) => p.id !== plan.id,
                                        ),
                                      }),
                                      "已移除这道菜；库存未扣减",
                                    )
                                  }
                                  disabled={busy || !!plan.cooking}
                                >
                                  <X size={13} />
                                </button>
                              </article>
                            );
                          })}
                          <button
                            className="add-dish"
                            aria-label={`为${d}${m}加一道菜`}
                            onClick={() => setForm({ day: d, meal: m })}
                          >
                            <Plus size={13} />
                            加一道菜
                          </button>
                        </>
                      ) : null}
                    </Slot>
                  );
                })}
              </div>
            ))}
          </div>
        </div>
        {visibleMeals.length === 0 && (
          <p className="hint" role="status">
            所有餐次均已隐藏。可以在餐次设置中开启其他餐次，或在厨房设置中显示默认餐次。
          </p>
        )}
        <DragOverlay dropAnimation={null} style={{ pointerEvents: "none" }}>
          {active &&
            (() => {
              const plan = state.plans.find((p) => `plan:${p.id}` === active);
              if (plan) {
                const recipe = recipeForPlan(state, plan);
                return (
                  <article className="planned-card drag-preview">
                    <Food image={recipe.image} name={recipe.name} />
                    <strong>{recipe.name}</strong>
                    <small>
                      {recipe.minutes ? `${recipe.minutes} 分钟 · ` : ""}
                      {plan.servings} 人份
                    </small>
                  </article>
                );
              }
              const recipe = state.recipes.find(
                (r) => r.id === active.replace("recipe:", ""),
              );
              if (!recipe) return null;
              return (
                <article className="pool-card drag-preview">
                  <div className="draggable">
                    <Food image={recipe.image} name={recipe.name} />
                    <div>
                      <strong>{recipe.name}</strong>
                      <small>
                        {recipe.minutes} 分钟 · {recipe.servings} 人份
                      </small>
                    </div>
                    <GripVertical size={15} />
                  </div>
                </article>
              );
            })()}
        </DragOverlay>
      </DndContext>
      <div className="planner-bottom panel">
        <div>
          <Badge tone="green">
            {persistent ? "菜单已保存在本机" : "采购需求随菜单更新"}
          </Badge>
          <p>
            {persistent
              ? "安排不会扣减库存。采购需求按未来餐次顺序计算，确认购买时更新库存。"
              : "安排仅生成需求，不代表实际下厨或使用食材。"}
          </p>
        </div>
        <div className="preview-items">
          {persistent && forecastError && (
            <span className="hint">采购计算失败，请到清单重试</span>
          )}
          {persistent &&
            forecast &&
            shoppingPending(forecast)
              .slice(0, 3)
              .map((i) => (
                <span key={i.id ?? `${i.ingredientId}|${i.unit}`}>
                  {i.name}{" "}
                  <b>
                    {quantityText(i.remaining)} {i.unit}
                  </b>
                </span>
              ))}
          {persistent && forecast && shoppingPending(forecast).length === 0 && (
            <span className="hint">暂无待买项目</span>
          )}
          {!persistent &&
            shopping.slice(0, 3).map((n) => (
              <span key={n.ingredientId}>
                {n.name} <b>{amount(n.toBuy, n.unit)}</b>
              </span>
            ))}
          {!persistent && shopping.length === 0 && (
            <Empty>本周需求已覆盖</Empty>
          )}
        </div>
        <button className="text-button" onClick={goShopping}>
          查看完整清单 <ArrowRight size={16} />
        </button>
      </div>
      {cookingPlan && (
        <CookingForm plan={cookingPlan} onClose={() => setCookingPlan(null)} />
      )}
      {form && <PlanForm {...form} onClose={() => setForm(null)} />}
      {showMealSettings && (
        <WeekMealSettings
          weekStart={weekStart}
          onClose={() => setShowMealSettings(false)}
        />
      )}
      <div className="calendar-caption">
        <ChevronLeft size={13} />
        周历可局部左右滚动，日期与餐次始终对应
        <ChevronRight size={13} />
      </div>
    </>
  );
}
import { quantityText } from "./domain/quantity";
