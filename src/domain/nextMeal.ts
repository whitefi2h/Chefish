import type { PlannedMeal } from "../model";
import { mealOrder } from "./weekMeals";
const ends: Record<string, number> = {
  早餐: 600,
  午餐: 840,
  下午茶: 1020,
  晚餐: 1260,
};
export function nextMeal(plans: PlannedMeal[], today: string, minute: number) {
  return plans
    .filter(
      (p) =>
        !p.cooking &&
        (p.day > today || (p.day === today && minute < (ends[p.meal] ?? 1440))),
    )
    .sort(
      (a, b) =>
        a.day.localeCompare(b.day) || mealOrder(a.meal) - mealOrder(b.meal),
    )[0];
}
export function nextMealDishes(
  plans: PlannedMeal[],
  today: string,
  minute: number,
) {
  const next = nextMeal(plans, today, minute);
  return next
    ? plans.filter(
        (p) => !p.cooking && p.day === next.day && p.meal === next.meal,
      )
    : [];
}
