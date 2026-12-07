import type { IngredientRow } from "./ingredientRows";

const metricUnit =
  "kilograms?|kg|grams?|g|millilit(?:er|re)s?|ml|lit(?:er|re)s?|l";
const amountPattern = "(?:\\d+ \\d+/\\d+|\\d+/\\d+|\\d+(?:[.,]\\d+)?)";
const units = `(?:${metricUnit}|fl\\.?\\s*oz\\.?|ounces?|oz\\.?|pounds?|lbs?\\.?|cups?|tablespoons?|tbsp\\.?|teaspoons?|tsp\\.?|cloves?)`;
const amount = `${amountPattern}(?:\\s*${units})?`;
const equivalent = `(?:\\s*\\([^)]+\\)|\\s+/\\s+${amountPattern}\\s*(?:${metricUnit}))`;
const leading = new RegExp(`^(${amount})(${equivalent})?\\s+(.+)$`, "i");
const trailing = new RegExp(
  `^(.+?)\\s+(${amount})(${equivalent})?(\\s*[-–]\\s+.+)?$`,
  "i",
);
const metric = new RegExp(`^(${amountPattern})\\s*(${metricUnit})$`, "i");
const measured = new RegExp(`^(${amountPattern})\\s*(${units})$`, "i");

const fractions: Record<string, string> = {
  "½": "1/2",
  "⅓": "1/3",
  "⅔": "2/3",
  "¼": "1/4",
  "¾": "3/4",
  "⅛": "1/8",
  "⅜": "3/8",
  "⅝": "5/8",
  "⅞": "7/8",
};
function normalize(value: string) {
  return value
    .replace(/[½⅓⅔¼¾⅛⅜⅝⅞]/g, (digit) => ` ${fractions[digit]}`)
    .replace(/\s+/g, " ")
    .trim();
}

export function westernIngredient(line: string): IngredientRow {
  const value = normalize(line);
  const prefix = value.match(leading);
  const suffix = prefix ? null : value.match(trailing);
  if (prefix)
    return {
      name: prefix[3].replace(/^of\s+/i, ""),
      amountText: `${prefix[1]}${prefix[2] ?? ""}`,
    };
  if (suffix)
    return {
      name: suffix[1],
      amountText: `${suffix[2]}${suffix[3] ?? ""}${suffix[4] ?? ""}`,
    };
  return { name: value, amountText: "见原文" };
}

function quantity(value: string) {
  return value.split(" ").reduce((sum, part) => {
    const [number, divisor = "1"] = part.replace(",", ".").split("/");
    return sum + Number(number) / Number(divisor);
  }, 0);
}

export function westernAmount(original: string, preferMetric: boolean): string {
  const value = normalize(original);
  const numeric = value.replace(/\s+[-–]\s+.+$/, "");
  if (!preferMetric) return value;
  const main = numeric.replace(/\([^)]*\)/g, "").trim();
  for (const candidate of [
    ...[...numeric.matchAll(/\(([^)]+)\)/g)].map((match) => match[1]),
    ...main.split(/\s+\/\s+/).reverse(),
  ]) {
    const explicit = candidate.trim().match(metric);
    if (!explicit) continue;
    const unit = explicit[2].toLowerCase();
    const volume = /^(?:ml|l|.*lit)/.test(unit);
    const scale = /^(?:kg|kilo|l)/.test(unit) ? 1000 : 1;
    return `${Number((quantity(explicit[1]) * scale).toFixed(6))} ${volume ? "ml" : "g"}`;
  }
  if (/^\d+$/.test(main)) return `${main} 个`;
  const match = main.match(measured);
  if (!match) return value;
  const unit = match[2].toLowerCase().replace(/[.\s]/g, "");
  const conversions: [RegExp, number, string][] = [
    [/^(?:oz|ounce)/, 28.3495, "g"],
    [/^(?:lb|pound)/, 453.592, "g"],
    [/^floz/, 29.5735, "ml"],
    [/^cup/, 236.588, "ml"],
    [/^(?:tbsp|tablespoon)/, 15, "ml"],
    [/^(?:tsp|teaspoon)/, 5, "ml"],
    [/^clove/, 1, "瓣"],
  ];
  const conversion = conversions.find(([pattern]) => pattern.test(unit));
  if (!conversion) return value;
  const [, factor, target] = conversion;
  const converted = quantity(match[1]) * factor;
  return Number.isFinite(converted) && converted > 0
    ? `${Number(converted.toPrecision(3))} ${target}`
    : value;
}
