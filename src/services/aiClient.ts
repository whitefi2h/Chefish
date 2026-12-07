import { invoke } from "@tauri-apps/api/core";
import { parseRecipe, type RecipeDraft } from "../RecipeEditor";
import {
  canonicalRecipeUrl,
  prefersMetricRecipeUnits,
  parseRecipeHtml,
  recipeTextFromHtml,
} from "../domain/recipeImport";
export type Provider = "deepseek" | "openai" | "gemini";
export interface AISettings {
  provider: Provider;
  model: string;
  timeout: number;
  maxTokens: number;
}
export interface AIStatus {
  settings: AISettings;
  configured: Provider[];
}
export const recipeSites = {
  xiachufang: "下厨房",
  giallozafferano: "GialloZafferano",
  recipetineats: "RecipeTin Eats",
  goodfood: "Good Food",
} as const;
export type RecipeSite = keyof typeof recipeSites;

export interface Candidate {
  id: string;
  title: string;
  url: string;
  snippet: string;
  rating: number | null;
  madeCount: number | null;
  author: string | null;
  source?: RecipeSite | "deepseek";
  siteRank?: number;
  fetchedAt?: number;
  verifiedAt?: number;
  ratingCount?: number | null;
  verification?: string;
  verificationError?: string;
}
export interface ChatMessage {
  recipeDraft?: RecipeDraft;
  candidates?: Candidate[];
  proposal?: AssistantProposal;
  proposalState?: "applied" | "rejected";
  role: "user" | "assistant";
  content: string;
}
export interface AssistantProposal {
  id: string;
  operations: string[];
  changes: { section: string; before: string; after: string }[];
  destructive: boolean;
  expectedRevision: string;
}
export interface Route {
  draft?: RecipeDraft;
  dataChanged?: boolean;
  limit?: number;
  proposal?: AssistantProposal;
  copy?: { title: string; text: string };
  page?: string;
  message: string;
  action:
    | "search"
    | "import"
    | "none"
    | "operate"
    | "navigate"
    | "copy_shopping"
    | "recipe_draft";
  query?: string;
  source?: RecipeSite;
  candidateId?: string;
  url?: string;
}
export const aiStatus = () => invoke<AIStatus>("kitchen_ai_settings");
export async function organizeRecipe(
  content: string,
  url: string,
  categories: string[],
): Promise<{ draft: RecipeDraft; warnings: string[] }> {
  const result = await invoke<{
    draft: Omit<RecipeDraft, "ingredients"> & {
      ingredients: { name: string; quantity: string; unit: string }[];
    };
    warnings: string[];
  }>("kitchen_ai_organize", {
    content,
    url: canonicalRecipeUrl(url),
    categories,
  });
  // The source text and downloaded images share the same step order.
  let source: {
    sourceSteps?: { title: string; body: string }[];
    imageSources?: { steps?: unknown[] };
  } = {};
  try {
    source = JSON.parse(content) ?? {};
  } catch {
    // Pasted plain text has no structured steps.
  }
  const sourceSteps =
    Array.isArray(source.sourceSteps) &&
    source.sourceSteps.length > 0 &&
    (source.sourceSteps.length > 1 || source.imageSources?.steps?.length)
      ? source.sourceSteps
      : undefined;
  const draft = parseRecipe(
    JSON.stringify({
      ...result.draft,
      ...(sourceSteps && {
        steps: sourceSteps.map((step) => step.body),
        stepTitles: sourceSteps.map((step) => step.title),
      }),
      ingredients: result.draft.ingredients.map((i) => ({
        ...i,
        quantity: Number(i.quantity),
      })),
    }),
  );
  const images = await importRecipeImages(content, url);
  if (images.media) draft.media = images.media;
  return { draft, warnings: [...result.warnings, ...images.warnings] };
}
// A model failure must not discard a recipe page that can be parsed directly.
export async function organizeRecipeFromHtml(
  html: string,
  url: string,
  categories: string[],
) {
  const content = recipeTextFromHtml(html);
  try {
    return await organizeRecipe(content, url, categories);
  } catch (modelError) {
    let result: ReturnType<typeof parseRecipeHtml>;
    try {
      result = parseRecipeHtml(html, url);
    } catch {
      throw modelError;
    }
    const images = await importRecipeImages(content, url);
    if (images.media) result.draft.media = images.media;
    result.warnings.push(
      "AI 整理未完成，已按原网页生成预览，请确认后导入。",
      ...images.warnings,
    );
    return result;
  }
}
export const canTranslateRecipes = prefersMetricRecipeUnits;
export const translateRecipesEnabled = () =>
  canTranslateRecipes() &&
  localStorage.getItem("chefish:translate-imports") === "true";

export async function translateRecipeDraft(result: {
  draft: RecipeDraft;
  warnings: string[];
}) {
  const { draft } = result;
  const yieldNotice =
    draft.subtitle.match(/(?:^|\n)原始份量：[^\n]+$/)?.[0] ?? "";
  const description = draft.subtitle.slice(
    0,
    draft.subtitle.length - yieldNotice.length,
  );
  const subtitle = description ? [description] : [];
  const textIngredients = draft.textIngredients ?? [];
  const titles = (draft.stepTitles ?? []).filter(Boolean);
  const names = [...draft.ingredients, ...textIngredients].map(
    (row) => row.name,
  );
  const texts = [draft.name, ...subtitle, ...names, ...draft.steps, ...titles];
  const limits = [
    120,
    ...subtitle.map(() => 2000),
    ...names.map(() => 120),
    ...draft.steps.map(() => 2000),
    ...titles.map(() => 120),
  ];
  try {
    const response = await invoke<string[]>("kitchen_translate_recipe", {
      texts,
    });
    const numbers = (s: string) =>
      (
        s
          .normalize("NFKC")
          .replaceAll("⁄", "/")
          .match(/\d+(?:[./]\d+)?|°\s*[FC]/gi) ?? []
      )
        .map((n) => n.replace(/\s/g, "").toUpperCase())
        .join("|");
    if (response.length !== texts.length) throw new Error("翻译条目数量有变化");
    let keptOriginal = false;
    const translated = texts.map((original, index) => {
      const value = response[index]?.trim();
      if (
        !value ||
        value.length > limits[index] ||
        numbers(value) !== numbers(original)
      ) {
        keptOriginal = true;
        return original;
      }
      return value;
    });
    if (
      !translated.some(
        (value, index) =>
          value !== texts[index] && /\p{Script=Han}/u.test(value),
      )
    )
      throw new Error("未取得中文翻译");
    let i = 0;
    return {
      ...result,
      warnings: keptOriginal
        ? [
            ...result.warnings,
            "部分内容未通过翻译校验，已保留对应原文，请核对后导入。",
          ]
        : result.warnings,
      draft: parseRecipe(
        JSON.stringify({
          ...draft,
          name: translated[i++],
          subtitle: subtitle.length
            ? translated[i++] + yieldNotice
            : draft.subtitle,
          ingredients: draft.ingredients.map((row) => ({
            ...row,
            name: translated[i++],
          })),
          textIngredients: textIngredients.map((row) => ({
            ...row,
            name: translated[i++],
          })),
          steps: draft.steps.map(() => translated[i++]),
          stepTitles: draft.stepTitles?.map((title) =>
            title ? translated[i++] : "",
          ),
        }),
      ),
    };
  } catch (error) {
    const missingModel =
      typeof error === "object" &&
      error !== null &&
      "code" in error &&
      error.code === "AI_NOT_CONFIGURED";
    return {
      ...result,
      warnings: [
        ...result.warnings,
        missingModel
          ? "已保留原文。请在「厨房设置 → AI 助手」配置模型后重新读取菜谱。"
          : "中文翻译未完成，已保留原文，请核对后导入。",
      ],
    };
  }
}

export async function previewWesternRecipe(
  html: string,
  url: string,
  translate = translateRecipesEnabled(),
) {
  const result = parseRecipeHtml(html, url);
  const sources = result.imageSources;
  const [preview, images] = await Promise.all([
    translate ? translateRecipeDraft(result) : result,
    sources?.cover || sources?.steps.length
      ? importRecipeImages(JSON.stringify({ imageSources: sources }), url)
      : { media: undefined, warnings: [] },
  ]);
  if (images.media) preview.draft.media = images.media;
  return {
    draft: preview.draft,
    warnings: [...preview.warnings, ...images.warnings],
  };
}

export async function importRecipeImages(
  content: string,
  url?: string,
): Promise<{ media?: import("../model").RecipeMedia; warnings: string[] }> {
  try {
    const result = await invoke<{
      media?: import("../model").RecipeMedia;
      warnings: string[];
    }>("kitchen_import_images", { content, url });
    return result ?? { warnings: [] };
  } catch {
    return { warnings: ["图片暂未能下载，文字内容仍可导入。"] };
  }
}
export function selectedUrl(
  route: Route,
  candidates: Candidate[],
  userText = "",
): string {
  if (route.candidateId) {
    const candidate = candidates.find((c) => c.id === route.candidateId);
    if (!candidate) throw new Error("候选已经变化，请重新选择");
    return canonicalRecipeUrl(candidate.url);
  }
  const selected = canonicalRecipeUrl(route.url ?? "");
  const supplied = userText.match(/https:\/\/[^\s<>"，。；）)]+/g) ?? [];
  if (
    !supplied.some((value) => {
      try {
        return canonicalRecipeUrl(value) === selected;
      } catch {
        return false;
      }
    })
  )
    throw new Error("请指定候选，或直接提供想整理的下厨房链接");
  return selected;
}
