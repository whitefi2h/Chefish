import { test, expect } from "@playwright/test";

test("drawer ignores single backdrop clicks and inside double clicks, and closes on backdrop double click", async ({
  page,
}) => {
  await page.goto("/");
  await page
    .getByRole("navigation")
    .getByRole("button", { name: "食材库存" })
    .click();
  await page
    .getByRole("button", { name: "查看牛肉批次", exact: true })
    .first()
    .click();
  const dialog = page.getByRole("dialog");
  await page.mouse.click(15, 150);
  await expect(dialog).toBeVisible();
  await dialog.getByRole("heading", { name: "食材详情 · 牛肉" }).dblclick();
  await expect(dialog).toBeVisible();
  await page.mouse.dblclick(15, 150);
  await expect(dialog).toHaveCount(0);
  expect(await page.evaluate(() => window.getSelection()?.toString())).toBe("");
});
test("center modal retains draft on backdrop and Escape; X closes", async ({
  page,
}) => {
  await page.goto("/");
  await page.getByRole("button", { name: "安排一餐", exact: true }).click();
  await page.getByLabel("用餐人数", { exact: true }).fill("4");
  await page.mouse.click(10, 10);
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByLabel("用餐人数", { exact: true })).toHaveValue("4");
  await page.getByRole("button", { name: "关闭面板" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
});
test("carousel arrows move one card, retain boundaries and native horizontal scrolling", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/");
  const prev = page.getByRole("button", { name: "上一张灵感菜谱" });
  const next = page.getByRole("button", { name: "下一张灵感菜谱" });
  const row = page.locator(".pool-row");
  await expect(prev).toBeDisabled();
  await expect(next).toBeEnabled();
  const step = await row.evaluate(
    (el) =>
      el.children[0].getBoundingClientRect().width +
      parseFloat(getComputedStyle(el).columnGap),
  );
  await next.click();
  await expect
    .poll(() => row.evaluate((el) => el.scrollLeft))
    .toBeCloseTo(step, 0);
  await expect(prev).toBeEnabled();
  await row.hover();
  await page.mouse.wheel(1500, 0);
  await expect(next).toBeDisabled();
  await prev.click();
  await expect(next).toBeEnabled();
  await expect(row).toHaveCSS("scrollbar-width", "none");
  await page.getByLabel("搜索候选菜谱").fill("牛排");
  await expect(prev).toBeDisabled();
  await expect(next).toBeDisabled();
});
test("create recipe, share inspiration from list and detail, arrange outside inspiration", async ({
  page,
}) => {
  await page.goto("/");
  await page
    .getByRole("navigation")
    .getByRole("button", { name: "我的菜谱" })
    .click();
  await page.getByRole("button", { name: "创建菜谱", exact: true }).click();
  await page.getByLabel("菜谱名称", { exact: true }).fill("家常西兰花");
  await page.getByLabel("食材1名称").fill("西兰花");
  await page.getByLabel("步骤1做法").fill("洗净。\n炒熟。");
  await page.getByRole("button", { name: "创建演示菜谱" }).click();
  await expect(
    page.getByRole("button", { name: "家常西兰花", exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "加入周灵感家常西兰花" }).click();
  await page
    .getByRole("button", { name: "查看家常西兰花", exact: true })
    .click();
  await page.getByRole("button", { name: "移出周灵感家常西兰花" }).click();
  await page
    .getByRole("button", { name: "加入周灵感家常西兰花" })
    .click({ button: "right" });
  await page.getByRole("button", { name: "添加到下周灵感" }).click();
  await page
    .getByRole("navigation")
    .getByRole("button", { name: "每周菜单" })
    .click();
  await expect(page.locator(".pool-row")).not.toContainText("家常西兰花");
  await page.getByRole("button", { name: "下一周", exact: true }).click();
  await expect(page.locator(".pool-row")).toContainText("家常西兰花");
  await page.getByRole("button", { name: "返回本周" }).click();
  await page.getByRole("button", { name: "安排一餐", exact: true }).click();
  await page.getByLabel("选择菜谱").selectOption({ label: "家常西兰花" });
  await page.getByRole("button", { name: "确认安排", exact: true }).click();
  await expect(page.locator('[data-slot="2026-10-18|晚餐"]')).toContainText(
    "家常西兰花",
  );
  await page.getByRole("button", { name: "为2026-10-18晚餐加一道菜" }).click();
  await page.getByLabel("选择菜谱").selectOption("__custom");
  await page.getByLabel("菜名", { exact: true }).fill("清蒸鱼");
  await page.getByRole("button", { name: "确认安排", exact: true }).click();
  const slot = page.locator('[data-slot="2026-10-18|晚餐"]');
  await expect(slot.locator(".planned-card")).toHaveCount(2);
  await expect(slot).toContainText("清蒸鱼");
  await expect(slot).toContainText("家常西兰花");
  await page
    .getByRole("navigation")
    .getByRole("button", { name: "采购清单" })
    .click();
  await expect(
    page.locator(".shopping-row").filter({ hasText: "西兰花" }),
  ).toContainText("100 g");
});
test("extra meals are enabled per week and hiding a meal preserves its dishes", async ({
  page,
}) => {
  await page.goto("/");
  await page
    .getByRole("navigation")
    .getByRole("button", { name: "每周菜单" })
    .click();
  await page.getByRole("button", { name: "餐次设置" }).click();
  const settings = page.getByRole("dialog", { name: "每周餐次" });
  await settings.getByRole("checkbox", { name: "下午茶" }).check();
  await settings.getByLabel("自定义餐次名称").fill("散步后加餐");
  await settings.getByRole("button", { name: "添加并开启" }).click();
  await expect(
    settings.getByRole("checkbox", { name: "散步后加餐" }),
  ).toBeChecked();
  await settings.getByRole("button", { name: "关闭面板" }).click();
  const slot = page.getByRole("button", { name: "安排10-18散步后加餐" });
  await expect(slot).toHaveText("安排散步后加餐");
  await slot.click();
  await expect(page.getByLabel("餐次", { exact: true })).toHaveValue(
    "散步后加餐",
  );
  await page.getByRole("button", { name: "确认安排" }).click();
  const meal = page.locator('[data-slot="2026-10-18|散步后加餐"]');
  await expect(meal.locator(".planned-card")).toHaveCount(1);
  await page.getByRole("button", { name: "下一周", exact: true }).click();
  await page.getByRole("button", { name: "餐次设置" }).click();
  await expect(
    settings.getByRole("checkbox", { name: "散步后加餐" }),
  ).not.toBeChecked();
  await expect(
    settings.getByRole("checkbox", { name: "下午茶" }),
  ).not.toBeChecked();
  await settings.getByRole("button", { name: "关闭面板" }).click();
  await page.getByRole("button", { name: "返回本周" }).click();
  await page.getByRole("button", { name: "餐次设置" }).click();
  await settings.getByRole("checkbox", { name: "散步后加餐" }).uncheck();
  await expect(meal).toHaveCount(0);
  await settings.getByRole("checkbox", { name: "散步后加餐" }).check();
  await expect(meal.locator(".planned-card")).toHaveCount(1);
});
test("JSON file import validates then previews before confirmation", async ({
  page,
}) => {
  await page.goto("/");
  await page
    .getByRole("navigation")
    .getByRole("button", { name: "我的菜谱" })
    .click();
  await page.getByRole("button", { name: "导入菜谱", exact: true }).click();
  await page.getByRole("button", { name: "JSON", exact: true }).click();
  await page.getByLabel("菜谱 JSON").fill('{"name":"broken"}');
  await page.getByRole("button", { name: "预览导入" }).click();
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(page.getByRole("button", { name: "确认导入" })).toHaveCount(0);
  const recipe = {
    name: "导入的冬瓜汤",
    category: "汤羹",
    minutes: 20,
    servings: 2,
    steps: ["煮熟冬瓜。"],
    ingredients: [{ name: "冬瓜", quantity: 300, unit: "g" }],
  };
  await page.getByLabel("选择 JSON 文件").setInputFiles({
    name: "recipe.json",
    mimeType: "application/json",
    buffer: Buffer.from(JSON.stringify(recipe)),
  });
  await expect(page.getByRole("button", { name: "确认导入" })).toBeVisible();
  await expect(
    page.locator(".recipe-card").filter({ hasText: "导入的冬瓜汤" }),
  ).toHaveCount(0);
  await page.getByRole("button", { name: "确认导入" }).click();
  await expect(
    page.locator(".recipe-card").filter({ hasText: "导入的冬瓜汤" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "未标注", exact: true }).click();
  await expect(
    page.locator(".recipe-card:visible").filter({ hasText: "导入的冬瓜汤" }),
  ).toHaveCount(1);
});
test("pantry categories can be added and assigned", async ({ page }) => {
  await page.goto("/");
  await page
    .getByRole("navigation")
    .getByRole("button", { name: "食材库存" })
    .click();
  await page.getByRole("button", { name: "管理分类" }).click();
  await page.getByLabel("新分类名称").fill("烘焙");
  await page.getByRole("button", { name: "添加分类" }).click();
  await page.getByRole("button", { name: "保存分类", exact: true }).click();
  await page
    .getByRole("button", { name: "查看口蘑 / 鲜蘑菇批次" })
    .first()
    .click();
  await page.getByLabel("食材所属分类").selectOption("烘焙");
  await page.getByRole("button", { name: "保存修改", exact: true }).click();
  await page.getByRole("button", { name: "关闭面板" }).click();
  await page
    .getByRole("group", { name: "类别筛选", exact: true })
    .getByRole("button", { name: "烘焙", exact: true })
    .click();
  await expect(page.locator("tbody tr")).toHaveCount(2);
});
