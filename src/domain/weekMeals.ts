import type { DemoState } from "../model";

const standardOrder = ["早餐", "午餐", "下午茶", "晚餐", "夜宵"];
export const suggestedMeals = ["下午茶", "夜宵"];

export function mealOrder(meal: string) {
  const index = standardOrder.indexOf(meal);
  return index < 0 ? standardOrder.length : index;
}

export function sortMeals(meals: string[]) {
  return meals.sort(
    (a, b) => mealOrder(a) - mealOrder(b) || a.localeCompare(b, "zh-CN"),
  );
}

export function enabledWeekMeals(state: DemoState, week: string) {
  return sortMeals(
    Object.entries(state.weekMeals?.[week] ?? {})
      .filter(([, enabled]) => enabled)
      .map(([name]) => name),
  );
}
