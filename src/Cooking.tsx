import StockSlider from "./StockSlider";
import { useEffect, useState, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import { Modal } from "./components";
import { stockLevelText } from "./domain/stock";
import { useDemo } from "./store";
import { errorMessage } from "./services/kitchenClient";
import { recipeForPlan, type PlannedMeal } from "./model";
export interface CookingPreview {
  planVersion: number;
  revision: string;
  rows: {
    ingredientId: string;
    name: string;
    unit: string;
    required: string;
    missing: string;
    lots: {
      id: string;
      version: number;
      stockRevision?: string;
      available: string;
      unit?: string;
      factor?: string;
      location: string;
      expires: string | null;
      review: boolean;
      suggested: string;
      measurement?: "exact" | "level";
      level?: number | null;
    }[];
  }[];
}
export function CookingForm({
  plan,
  onClose,
}: {
  plan: PlannedMeal;
  onClose: () => void;
}) {
  const { state, today, mutate, busy } = useDemo();
  const [levelChanges, setLevelChanges] = useState<
    Record<
      string,
      {
        level: number;
        expected_version: number;
        expected_stock_revision?: string;
      }
    >
  >({});
  const changesRef = useRef(levelChanges);
  useEffect(() => {
    changesRef.current = levelChanges;
  }, [levelChanges]);
  const interpretEpoch = useRef(0);
  const submitting = useRef(false);
  const [saving, setSaving] = useState(false);
  const touchedLevels = useRef(new Set<string>());
  const [servings, setServings] = useState(plan.servings);
  const [date, setDate] = useState(plan.day);
  const [note, setNote] = useState("");
  const [record, setRecord] = useState("");
  const [interpreting, setInterpreting] = useState(false);
  const [summary, setSummary] = useState("");
  const [assumptions, setAssumptions] = useState<string[]>([]);
  const [preview, setPreview] = useState<CookingPreview>();
  const [loadingPreview, setLoadingPreview] = useState(true);
  const [error, setError] = useState("");
  const [refresh, setRefresh] = useState(0);
  const stockRevision = state.dataRevision;
  useEffect(() => {
    let alive = true;
    interpretEpoch.current += 1;
    setInterpreting(false);
    setLoadingPreview(true);
    invoke<CookingPreview>("kitchen_cooking", {
      planId: plan.id,
      servings,
      date,
      lotIds: Object.keys(changesRef.current),
    })
      .then((p) => {
        if (!alive) return;
        setPreview(p);
        const ids = new Set(p.rows.flatMap((r) => r.lots.map((l) => l.id)));
        setLevelChanges((v) =>
          Object.fromEntries(Object.entries(v).filter(([id]) => ids.has(id))),
        );
        for (const id of touchedLevels.current)
          if (!ids.has(id)) touchedLevels.current.delete(id);
        setError("");
      })
      .catch((e) => {
        if (alive) {
          setPreview(undefined);
          setError(errorMessage(e));
        }
      })
      .finally(() => {
        if (alive) setLoadingPreview(false);
      });
    return () => {
      alive = false;
      interpretEpoch.current += 1;
    };
  }, [plan.id, servings, date, refresh, stockRevision]);
  const previewLots = preview?.rows.flatMap((r) => r.lots) ?? [];
  const conflicts = Object.entries(levelChanges).filter(([id, change]) => {
    const lot = previewLots.find((l) => l.id === id);
    return (
      !lot ||
      (change.expected_stock_revision && lot.stockRevision
        ? change.expected_stock_revision !== lot.stockRevision
        : change.expected_version !== lot.version)
    );
  });
  const ready = !!preview && !loadingPreview && !conflicts.length;
  async function interpretRecord() {
    const epoch = ++interpretEpoch.current;
    setInterpreting(true);
    setError("");
    try {
      const result = await invoke<{
        preview: CookingPreview;
        summary: string;
        assumptions: string[];
        levels?: {
          lot_id: string;
          expected_version: number;
          expected_stock_revision?: string;
          level: number;
        }[];
      }>("kitchen_cooking_interpret", {
        planId: plan.id,
        servings,
        date,
        record,
      });
      if (epoch !== interpretEpoch.current || submitting.current) return null;
      setPreview((previous) => {
        const ids = new Set(
          result.preview.rows.flatMap((r) => r.lots.map((l) => l.id)),
        );
        const manualRows = (previous?.rows ?? [])
          .map((r) => ({
            ...r,
            lots: r.lots.filter(
              (l) => touchedLevels.current.has(l.id) && !ids.has(l.id),
            ),
          }))
          .filter((r) => r.lots.length);
        return {
          ...result.preview,
          rows: [...result.preview.rows, ...manualRows],
        };
      });
      setLevelChanges((previous) => ({
        ...Object.fromEntries(
          Object.entries(previous).filter(([id]) =>
            touchedLevels.current.has(id),
          ),
        ),
        ...Object.fromEntries(
          (result.levels ?? [])
            .filter((c) => !touchedLevels.current.has(c.lot_id))
            .map((c) => [
              c.lot_id,
              {
                level: c.level,
                expected_version: c.expected_version,
                expected_stock_revision: c.expected_stock_revision,
              },
            ]),
        ),
      }));
      setSummary(result.summary);
      setAssumptions(result.assumptions ?? []);
      return result;
    } catch (e) {
      if (epoch === interpretEpoch.current && !submitting.current)
        setError(errorMessage(e));
      return null;
    } finally {
      if (epoch === interpretEpoch.current) setInterpreting(false);
    }
  }
  return (
    <>
      <Modal title="完成烹饪" onClose={onClose}>
        <form
          className="form-stack cooking-form"
          onSubmit={async (e) => {
            e.preventDefault();
            if (!preview || !ready || submitting.current) return;
            submitting.current = true;
            setSaving(true);
            setError("");
            try {
              const saved = await mutate(
                {
                  type: "complete_level_cooking",
                  changes: Object.entries(levelChanges).map(
                    ([lot_id, change]) => ({ lot_id, ...change }),
                  ),
                  draft: {
                    plan_id: plan.id,
                    expected_version: preview.planVersion,
                    expected_revision: preview.revision,
                    servings,
                    date,
                    note,
                    record,
                    acknowledged: true,
                    consumptions: [],
                  },
                },
                (s) => s,
                "烹饪已完成，记录与剩余状态已保存",
              );
              if (saved) {
                interpretEpoch.current += 1;
                onClose();
              } else
                setError(
                  "本次未保存，文字和拉杆调整仍保留。请核对提示后重试；库存有变化时可刷新建议。",
                );
            } catch (error) {
              setError(errorMessage(error));
            } finally {
              submitting.current = false;
              setSaving(false);
            }
          }}
        >
          <div>
            <h3>{recipeForPlan(state, plan).name}</h3>
          </div>
          <div className="form-row">
            <label>
              实际人数
              <input
                aria-label="实际人数"
                disabled={interpreting || saving}
                type="number"
                min="1"
                max="12"
                required
                value={servings}
                onChange={(e) => {
                  setPreview(undefined);
                  setServings(Number(e.target.value));
                }}
              />
            </label>
            <label>
              烹饪日期
              <input
                aria-label="烹饪日期"
                disabled={interpreting || saving}
                type="date"
                min="1900-01-01"
                max={today}
                required
                value={date}
                onChange={(e) => {
                  setPreview(undefined);
                  setDate(e.target.value);
                }}
              />
            </label>
          </div>
          <section className="cooking-levels" aria-label="剩余库存">
            {preview?.rows.flatMap((r) =>
              r.lots.map((l) => (
                <div className="cooking-level-row" key={l.id}>
                  <strong>
                    {r.name}
                    {r.lots.length > 1 ? ` · ${l.location}` : ""}
                  </strong>
                  <StockSlider
                    name={r.name}
                    value={levelChanges[l.id]?.level ?? l.level ?? 1}
                    disabled={busy || saving}
                    onTouch={() => touchedLevels.current.add(l.id)}
                    onChange={(level) => {
                      touchedLevels.current.add(l.id);
                      setLevelChanges((v) => ({
                        ...v,
                        [l.id]: {
                          level,
                          expected_version: l.version,
                          expected_stock_revision: l.stockRevision,
                        },
                      }));
                    }}
                  />
                </div>
              )),
            )}
          </section>
          {conflicts.map(([id]) => {
            const row = preview?.rows.find((r) =>
              r.lots.some((l) => l.id === id),
            );
            const lot = row?.lots.find((l) => l.id === id);
            return (
              <section key={id} role="alert" className="cooking-ai-summary">
                <p>
                  {row?.name ?? "这批食材"}
                  的库存已变化，请核对。你的选择仍保留。
                </p>
                {lot && (
                  <p className="hint">
                    {lot.location} · 最新：{stockLevelText(lot.level ?? 1)}
                  </p>
                )}
                <div className="actions">
                  {lot && (
                    <button
                      type="button"
                      onClick={() =>
                        setLevelChanges((v) => ({
                          ...v,
                          [id]: {
                            ...v[id],
                            expected_version: lot.version,
                            expected_stock_revision: lot.stockRevision,
                          },
                        }))
                      }
                    >
                      保留我的选择
                    </button>
                  )}
                  <button
                    type="button"
                    onClick={() => {
                      touchedLevels.current.delete(id);
                      setLevelChanges((v) => {
                        const next = { ...v };
                        delete next[id];
                        return next;
                      });
                    }}
                  >
                    {lot ? "使用最新档位" : "移除这项调整"}
                  </button>
                </div>
              </section>
            );
          })}
          <label>
            烹饪记录
            <textarea
              aria-label="烹饪记录"
              maxLength={4000}
              rows={2}
              value={record}
              disabled={interpreting || saving}
              onChange={(e) => {
                setRecord(e.target.value);
                setSummary("");
                setAssumptions([]);
              }}
              placeholder="例如：肉酱用完了，大蒜和迷迭香各用了一点点，洋葱用了半个。"
            />
          </label>
          <label>
            烹饪手记（选填）
            <textarea
              aria-label="烹饪心得"
              maxLength={2000}
              disabled={saving}
              value={note}
              onChange={(e) => setNote(e.target.value)}
              placeholder="记录口味、火候，或下次想改进的地方。"
            />
          </label>
          <div className="cooking-record-actions">
            <button
              type="button"
              disabled={
                !record.trim() || !ready || interpreting || busy || saving
              }
              onClick={() => void interpretRecord()}
            >
              {interpreting ? "AI 正在整理…" : "AI 识别剩余情况"}
            </button>
          </div>
          {summary && (
            <section className="cooking-ai-summary" role="status">
              <strong>{summary}</strong>
              {assumptions.map((a, i) => (
                <p className="hint" key={i}>
                  {a}
                </p>
              ))}
            </section>
          )}
          {error ? (
            <div role="alert">{error}</div>
          ) : (
            !preview && <p role="status">正在读取批次建议…</p>
          )}
          <div className="actions">
            <button
              type="button"
              disabled={busy || saving}
              onClick={() => {
                setRefresh((n) => n + 1);
              }}
            >
              刷新建议
            </button>
            <button
              className="primary"
              type="submit"
              disabled={busy || saving || !ready}
            >
              确认完成
            </button>
          </div>
        </form>
      </Modal>
    </>
  );
}
