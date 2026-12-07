import { useState } from "react";
import {
  canTranslateRecipes,
  translateRecipesEnabled,
} from "./services/aiClient";

export default function RecipeTranslationOption() {
  const [enabled, setEnabled] = useState(translateRecipesEnabled);
  if (!canTranslateRecipes()) return null;
  return (
    <div className="settings-row">
      <div>
        <label htmlFor="translate-imports">外站菜谱自动翻译为中文</label>
        <p>
          立即生效。使用「AI
          助手」中配置的模型翻译新导入的菜谱，包括通过厨房助手导入的菜谱。
        </p>
      </div>
      <label className="settings-switch">
        <input
          id="translate-imports"
          type="checkbox"
          role="switch"
          checked={enabled}
          onChange={(event) => {
            const next = event.target.checked;
            localStorage.setItem("chefish:translate-imports", String(next));
            setEnabled(next);
          }}
        />
        <span aria-hidden="true" />
      </label>
    </div>
  );
}
