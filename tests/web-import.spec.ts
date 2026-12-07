import { test, expect } from "@playwright/test";
import { initialState } from "../src/fixtures/demo";

const url = "https://www.xiachufang.com/recipe/123456/";
const html = `<html><script>window.importExecuted=true</script><img src="https://example.invalid/leak"><script type="application/ld+json">${JSON.stringify(
  {
    "@graph": [
      {
        "@type": "Recipe",
        name: "本地导入测试菜",
        author: { name: "合成作者" },
        recipeIngredient: ["豆腐 0.5千克", "水 50ml", "盐 适量"],
        totalTime: "PT25M",
        recipeYield: "3人份",
        recipeInstructions: [
          { "@type": "HowToStep", name: "备料", text: "切成小块。" },
          {
            "@type": "HowToSection",
            itemListElement: [{ "@type": "HowToStep", text: "小火煮熟。" }],
          },
        ],
      },
    ],
  },
)}</script></html>`;

async function openImport(page: import("@playwright/test").Page) {
  await page.goto("/");
  await page
    .getByRole("navigation")
    .getByRole("button", { name: "我的菜谱" })
    .click();
  await page.getByRole("button", { name: "导入菜谱", exact: true }).click();
  await page.getByRole("button", { name: "菜谱网站 / HTML" }).click();
  await page.getByLabel("菜谱链接").fill(url);
}
async function loadHtml(page: import("@playwright/test").Page, value = html) {
  await page.getByLabel("或选择本地 HTML").setInputFiles({
    name: "recipe.html",
    mimeType: "text/html",
    buffer: Buffer.from(value),
  });
}

test("HTML stays inert, editable import preserves author, quantities and step titles", async ({
  page,
}) => {
  let external = 0;
  page.on("request", (request) => {
    if (request.url().includes("example.invalid")) external++;
  });
  await openImport(page);
  await loadHtml(page);
  await expect(
    page.getByRole("heading", { name: "本地导入测试菜" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "编辑后导入" }).click();
  const tagToggle = page.getByRole("button", { name: "修改标签", exact: true });
  await expect(tagToggle).toHaveAttribute("aria-expanded", "false");
  await expect(page.getByLabel("搜索可用菜谱标签")).toHaveCount(0);
  await page.screenshot({
    path: "docs/screenshots/compact-cards/import-collapsed.png",
    animations: "disabled",
  });
  await tagToggle.click();
  await page.getByRole("button", { name: "快手菜", exact: true }).click();
  await page.getByRole("button", { name: "收起标签", exact: true }).click();
  await expect(page.locator(".tag-picker-summary")).toContainText("快手菜");
  await expect(page.getByLabel("食材1用量")).toHaveValue("500 g");
  await expect(page.getByLabel("食材3名称")).toHaveValue("盐");
  await expect(page.getByLabel("食材3用量")).toHaveValue("适量");
  await expect(page.getByLabel("原作者")).toHaveValue("合成作者");
  await expect(page.getByLabel("步骤1标题")).toHaveValue("备料");
  await page.getByLabel("菜谱名称", { exact: true }).fill("确认后的名字");
  await page.getByRole("button", { name: "确认导入", exact: true }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await page
    .locator(".recipe-card")
    .filter({ hasText: "确认后的名字" })
    .locator(".recipe-title")
    .click();
  await expect(page.locator(".recipe-source")).toContainText("合成作者");
  expect(external).toBe(0);
  expect(await page.evaluate(() => "importExecuted" in window)).toBe(false);
});

test("same source with changed name requires explicit copy or revision", async ({
  page,
}) => {
  const state = initialState();
  state.recipes[0].source = { url, author: "作者", ingredientText: [] };
  await page.addInitScript((state) => {
    Object.assign(window, {
      isTauri: true,
      __TAURI_INTERNALS__: {
        invoke: async (name: string) => {
          if (name === "kitchen_bootstrap") return state;
          throw { message: "只读测试" };
        },
      },
    });
  }, state);
  await openImport(page);
  await loadHtml(page);
  await expect(page.getByRole("button", { name: "编辑后导入" })).toBeDisabled();
  await page.getByLabel("导入方式").selectOption("copy");
  await expect(page.getByRole("button", { name: "编辑后导入" })).toBeEnabled();
});

test("unsupported HTML and site rejection leave the import dialog usable", async ({
  page,
}) => {
  await openImport(page);
  await loadHtml(page, "<h1>访问受限</h1>");
  await expect(page.getByRole("alert")).toContainText("未找到菜谱正文");
  await page.getByRole("button", { name: "读取链接", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("桌面版");
  await loadHtml(
    page,
    '<h1 class="page-title">旧版页面菜谱</h1><div class="ings"><table><tr><td class="name">豆腐</td><td class="unit">100克</td></tr></table></div><div class="steps"><li><p class="text">煮熟。</p></li></div>',
  );
  await expect(
    page.getByRole("heading", { name: "旧版页面菜谱" }),
  ).toBeVisible();
});

test("native URL bridge previews HTML and save failure retains the edited import draft", async ({
  page,
}) => {
  await page.addInitScript(
    ({ state, html }) => {
      Object.assign(window, {
        isTauri: true,
        __TAURI_INTERNALS__: {
          invoke: async (name: string, args: unknown) => {
            if (name === "kitchen_bootstrap") return state;
            if (name === "kitchen_import_url") return html;
            if (name === "kitchen_execute") {
              Object.assign(window, { attemptedImport: args });
              throw {
                code: "DATABASE_LOCKED",
                message: "数据库暂时忙，请保留草稿重试",
              };
            }
            throw { message: "未实现测试命令" };
          },
        },
      });
    },
    { state: initialState(), html },
  );
  await openImport(page);
  await page.getByRole("button", { name: "读取链接", exact: true }).click();
  await page.getByRole("button", { name: "编辑后导入" }).click();
  await page.getByLabel("菜谱名称", { exact: true }).fill("失败时保留的菜名");
  await page.getByRole("button", { name: "确认导入", exact: true }).click();
  await expect(page.getByLabel("菜谱名称", { exact: true })).toHaveValue(
    "失败时保留的菜名",
  );
  await expect(page.getByLabel("原作者")).toHaveValue("合成作者");
  const captured = await page.evaluate(
    () =>
      (
        window as unknown as {
          attemptedImport: {
            command: {
              draft: {
                source: { url: string };
                ingredients: { quantity: string }[];
              };
            };
          };
        }
      ).attemptedImport,
  );
  expect(captured.command.draft.source.url).toBe(url);
  expect(captured.command.draft.ingredients[0].quantity).toBe("500");
});

for (const [width, height] of [
  [1280, 800],
  [1440, 900],
  [1920, 1080],
]) {
  test(`import preview layout ${width}`, async ({ page }) => {
    await page.setViewportSize({ width, height });
    await openImport(page);
    await page.screenshot({
      path: `docs/screenshots/web-import/${width}-source.png`,
      animations: "disabled",
    });
    await loadHtml(page);
    await page.getByRole("button", { name: "编辑后导入" }).click();
    await expect(page.getByRole("dialog")).toBeVisible();
    await page.screenshot({
      path: `docs/screenshots/web-import/${width}-preview.png`,
      animations: "disabled",
    });
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    ).toBe(true);
  });
}

test("visible source ingredients remain authoritative and unified amounts can change type", async ({
  page,
}) => {
  await openImport(page);
  const pairs = [
    ["瘦肉", "150克"],
    ["青椒", "3个"],
    ["蒜末", "3瓣"],
    ["味达美生抽", "2勺"],
    ["味达美蚝油", "1勺"],
    ["料酒", "1勺"],
    ["生粉", "2勺"],
    ["盐", "2克"],
    ["糖", "5克"],
  ];
  const table = `<h1 class="page-title">青椒肉丝测试</h1><div class="ings"><table>${pairs.map(([name, amount]) => `<tr><td class="name">${name}</td><td class="unit">${amount}</td></tr>`).join("")}</table></div><div class="steps"><li><p class="text">加生抽一勺、盐少许、糖少许，炒熟。</p></li></div>`;
  const rows = await page.evaluate(async (html) => {
    const { recipeTextFromHtml } = await import(
      ["/src/domain/recipeImport.ts"].join("")
    );
    return JSON.parse(recipeTextFromHtml(html)).ingredientRows;
  }, table);
  expect(rows).toEqual(
    pairs.map(([name, amountText]) => ({ name, amountText })),
  );
  await loadHtml(page, table);
  await page.getByRole("button", { name: "编辑后导入" }).click();
  const editor = page.getByRole("dialog");
  await expect(editor.locator(".text-ingredient-edit")).toHaveCount(9);
  await expect(editor.getByRole("heading", { name: "原文用量" })).toHaveCount(
    0,
  );
  // The source rows above are retained verbatim; the editor uses the shared
  // ingredient standard (蒜末 -> 大蒜, 3 瓣 -> 15 g).
  const garlic = editor.locator(
    '.text-ingredient-edit:has(input[value="大蒜"])',
  );
  const sugar = editor.locator('.text-ingredient-edit:has(input[value="糖"])');
  await expect(garlic.getByRole("textbox").nth(1)).toHaveValue("15 g");
  await sugar.getByRole("textbox").nth(1).fill("少许");
  await garlic.getByRole("textbox").nth(1).fill("5 g");
  await editor.getByRole("button", { name: "确认导入", exact: true }).click();
  await expect(editor).toHaveCount(0);
  await page
    .locator(".recipe-card")
    .filter({ hasText: "青椒肉丝测试" })
    .locator(".recipe-title")
    .click();
  await expect(page.locator(".ingredient-line")).toHaveCount(9);
  await expect(
    page.locator(".ingredient-line").filter({ hasText: "糖" }),
  ).toContainText("少许");
  await expect(
    page.locator(".ingredient-line").filter({ hasText: "大蒜" }),
  ).toContainText("5 g");
});

test("visible steps and their original images survive a flattened source and model result", async ({
  page,
}) => {
  await page.goto("/");
  const result = await page.evaluate(
    async ({ url }) => {
      const html = `<h1 class="page-title">三步菜</h1>
      <script type="application/ld+json">{"@type":"Recipe","name":"三步菜","recipeInstructions":"切块，然后煮，最后沥干。"}</script>
      <ol class="steps">
        <li><p class="text">切块。</p><img data-src="https://i2.chuimg.com/1.jpg"></li>
        <li><p class="text">煮熟。</p></li>
        <li><p class="text">沥干。</p><img src="data:image/gif;base64,AAA" srcset="https://i2.chuimg.com/3.jpg 900w"></li>
      </ol>`;
      const { parseRecipeHtml } = await import(
        ["/src/domain/recipeImport.ts"].join("")
      );
      const { organizeRecipeFromHtml } = await import(
        ["/src/services/aiClient.ts"].join("")
      );
      const { draft } = parseRecipeHtml(html, url);
      const imageSources: { steps?: unknown[] } = {};
      Object.assign(window, {
        __TAURI_INTERNALS__: {
          invoke: async (name: string, args: { content: string }) => {
            if (name === "kitchen_ai_organize")
              return {
                draft: { ...draft, steps: ["合并的一步"], stepTitles: [""] },
                warnings: [],
              };
            Object.assign(imageSources, JSON.parse(args.content).imageSources);
            return { warnings: [] };
          },
        },
      });
      const organized = await organizeRecipeFromHtml(html, url, []);
      return {
        original: draft.steps,
        organized: organized.draft.steps,
        images: imageSources.steps,
      };
    },
    { url },
  );
  expect(result.original).toEqual(["切块。", "煮熟。", "沥干。"]);
  expect(result.organized).toEqual(result.original);
  expect(result.images).toEqual([
    { url: "https://i2.chuimg.com/1.jpg", sourceStep: 1 },
    { url: "https://i2.chuimg.com/3.jpg", sourceStep: 3 },
  ]);
});

test("western search focuses the preview and retains source metric quantities when translated", async ({
  page,
}) => {
  const sourceUrl =
    "https://www.giallozafferano.com/recipes/Traditional-carbonara.html";
  const source = {
    "@type": "Recipe",
    name: "Carbonara",
    description: "It&#39;s a classic.",
    author: { name: "Test Kitchen" },
    recipeYield: ["4 servings"],
    totalTime: "PT25M",
    recipeIngredient: ["Pasta 10 oz", "1 1/2 cups flour", "Salt to taste"],
    recipeInstructions: [
      { "@type": "HowToStep", text: "Cook for 8 minutes." },
      { "@type": "HowToStep", text: "Rest for 2 minutes." },
    ],
  };
  await page.addInitScript(
    ({ state, source, sourceUrl }) => {
      Object.assign(window, {
        isTauri: true,
        translationCalls: 0,
        __TAURI_INTERNALS__: {
          invoke: async (name: string, args: Record<string, unknown>) => {
            if (name === "kitchen_bootstrap") return state;
            if (name === "kitchen_ai_settings")
              return {
                settings: { provider: "deepseek" },
                configured: ["deepseek"],
              };
            if (name === "kitchen_ai_search") {
              if (
                args.source !== "giallozafferano" ||
                args.query !== "carbonara"
              )
                throw new Error("unexpected search parameters");
              return [
                {
                  id: sourceUrl,
                  url: sourceUrl,
                  title: "Carbonara",
                  source: "giallozafferano",
                },
              ];
            }
            if (name === "kitchen_import_url")
              return (
                '<script type="application/ld+json">' +
                JSON.stringify(source) +
                '</script><div class="gz-content-recipe-author"><strong>Recipe Author</strong></div>' +
                '<dl class="gz-list-ingredients"><dd class="gz-ingredient"><a>Pasta</a><span>10 oz (320 g)</span></dd>' +
                '<dd class="gz-ingredient"><a>Flour</a><span>1 1/2 cups</span></dd>' +
                '<dd class="gz-ingredient"><a>Salt</a><span>to taste</span></dd></dl>' +
                '<div class="gz-content-recipe-step"><img src="/images/first.jpg"></div>' +
                '<div class="gz-content-recipe-step"></div>'
              );
            if (name === "kitchen_import_images") {
              const { imageSources } = JSON.parse(String(args.content));
              if (
                imageSources.steps[0]?.url !== "/images/first.jpg" ||
                imageSources.steps[0]?.sourceStep !== 1
              )
                throw new Error("missing source step image");
              return {
                media: {
                  cover:
                    "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+/pG0AAAAASUVORK5CYII=",
                  steps: [],
                },
                warnings: ["原图提取成功"],
              };
            }
            if (name === "kitchen_translate_recipe") {
              const w = window as unknown as { translationCalls: number };
              w.translationCalls++;
              const words: Record<string, string> = {
                Carbonara: "卡邦尼意面",
                "It's a classic.": "这是道经典菜。",
                Flour: "面粉",
                Pasta: "意面",
                Salt: "盐",
                "Cook for 8 minutes.": "煮 8 分钟。",
                "Rest for 2 minutes.": "静置 20 分钟。",
              };
              return (args.texts as string[]).map(
                (text) => words[text] ?? text,
              );
            }
            throw new Error("unexpected command " + name);
          },
        },
      });
    },
    { state: initialState(), source, sourceUrl },
  );
  await openImport(page);
  await page.getByLabel("菜名关键词").fill("carbonara");
  await page.getByRole("button", { name: "搜索菜谱", exact: true }).click();
  await page.getByRole("button", { name: "Carbonara", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Carbonara" })).toBeVisible();
  await expect(page.locator(".panel:focus")).toContainText(
    "3 项食材 · 2 个步骤",
  );
  await expect(page.getByText("原图提取成功")).toBeVisible();
  await expect(
    page.getByRole("button", { name: "编辑后导入" }),
  ).toBeInViewport();
  expect(
    await page.evaluate(
      () =>
        (window as unknown as { translationCalls: number }).translationCalls,
    ),
  ).toBe(0);
  await expect(page.getByLabel("外站菜谱自动翻译为中文")).toHaveCount(0);
  await page.getByRole("button", { name: "关闭面板" }).click();
  await page.getByRole("button", { name: "打开厨房设置" }).click();
  await page.getByRole("tab", { name: "通用" }).click();
  const translation = page.getByRole("switch", {
    name: "外站菜谱自动翻译为中文",
  });
  await expect(translation).not.toBeChecked();
  await translation.check();
  await openImport(page);
  await page.getByLabel("菜名关键词").fill("carbonara");
  await page.getByRole("button", { name: "搜索菜谱", exact: true }).click();
  await page.getByRole("button", { name: "Carbonara", exact: true }).click();
  await expect(page.getByRole("heading", { name: "卡邦尼意面" })).toBeVisible();
  await expect(page.getByText(/部分内容未通过翻译校验/)).toBeVisible();
  await page.getByRole("button", { name: "编辑后导入" }).click();
  await expect(page.getByLabel("原作者")).toHaveValue("Recipe Author");
  await expect(page.getByLabel("菜谱简介")).toHaveValue(/这是道经典菜。/);
  await expect(page.getByLabel("步骤1做法")).toHaveValue("煮 8 分钟。");
  await expect(page.getByLabel("步骤2做法")).toHaveValue("Rest for 2 minutes.");
  await expect(page.getByLabel("食材1用量")).toHaveValue("320 g");
  await expect(page.getByLabel("食材2用量")).toHaveValue("355 ml");
  await expect(page.getByLabel("食材3用量")).toHaveValue("to taste");
  const equivalent = await page.evaluate(async () => {
    const { westernIngredient, westernAmount } = await import(
      ["/src/domain/westernIngredients.ts"].join("")
    );
    const row = westernIngredient("1.5 lb / 750 g chicken thigh fillets");
    return {
      ...row,
      metric: westernAmount(row.amountText, true),
      original: westernAmount(row.amountText, false),
    };
  });
  expect(equivalent).toEqual({
    name: "chicken thigh fillets",
    amountText: "1.5 lb / 750 g",
    metric: "750 g",
    original: "1.5 lb / 750 g",
  });
});
