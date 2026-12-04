import { useState } from "react";
import {
  canTranslateRecipes,
  translateRecipesEnabled,
} from "./services/aiClient";

export default function RecipeTranslationOption({
  configured,
  disabled,
}: {
  configured: boolean;
  disabled?: boolean;
}) {
  const [enabled, setEnabled] = useState(translateRecipesEnabled);
  if (!canTranslateRecipes()) return null;
  return (
    <label className="check-label">
      <input
        type="checkbox"
        checked={enabled && configured}
        disabled={disabled || !configured}
        onChange={(event) => {
          const next = event.target.checked;
          localStorage.setItem("chefish:translate-imports", String(next));
          setEnabled(next);
        }}
      />
      <span>外站菜谱自动翻译为中文</span>
    </label>
  );
}
