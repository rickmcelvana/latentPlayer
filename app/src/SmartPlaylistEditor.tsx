// The smart playlist editor (Phase 4 M7): a name, rules, an order and a limit,
// with what they match counted live against the library as it is now.
import { useMemo, useState } from "react";
import type { LibraryTrack } from "./library";
import {
  FIELDS,
  OPS,
  SORTS,
  evaluate,
  kindOf,
  ruleFor,
  type SmartField,
  type SmartOp,
  type SmartRule,
  type SmartRules,
  type SmartSort,
} from "./smart";

interface Props {
  rows: LibraryTrack[];
  initialName: string;
  initialRules: SmartRules;
  onSave: (name: string, rules: SmartRules) => void;
  onCancel: () => void;
}

export function SmartPlaylistEditor({ rows, initialName, initialRules, onSave, onCancel }: Props) {
  const [name, setName] = useState(initialName);
  const [rules, setRules] = useState<SmartRules>(initialRules);

  const matched = useMemo(() => evaluate(rules, rows), [rules, rows]);
  const minutes = Math.round(matched.reduce((sum, row) => sum + (row.durationSeconds ?? 0), 0) / 60);

  const setRule = (index: number, rule: SmartRule) =>
    setRules({ ...rules, rules: rules.rules.map((r, i) => (i === index ? rule : r)) });
  const removeRule = (index: number) => setRules({ ...rules, rules: rules.rules.filter((_, i) => i !== index) });

  return (
    <form
      className="smart-editor"
      onSubmit={(e) => {
        e.preventDefault();
        if (name.trim()) onSave(name.trim(), rules);
      }}
    >
      <input
        type="text"
        placeholder="Smart playlist name"
        aria-label="Smart playlist name"
        value={name}
        onChange={(e) => setName(e.target.value)}
        autoFocus
      />
      <label className="smart-line">
        Match
        <select
          value={rules.match}
          onChange={(e) => setRules({ ...rules, match: e.target.value as "all" | "any" })}
        >
          <option value="all">all</option>
          <option value="any">any</option>
        </select>
        of these rules
      </label>

      {rules.rules.map((rule, index) => (
        <RuleRow
          key={index}
          rule={rule}
          onChange={(next) => setRule(index, next)}
          onRemove={() => removeRule(index)}
        />
      ))}
      <button
        type="button"
        className="btn-sm smart-add"
        onClick={() => setRules({ ...rules, rules: [...rules.rules, ruleFor("artist")] })}
      >
        + Add rule
      </button>

      <div className="smart-line">
        <label>
          Order
          <select value={rules.sort} onChange={(e) => setRules({ ...rules, sort: e.target.value as SmartSort })}>
            {SORTS.map((s) => (
              <option key={s.sort} value={s.sort}>
                {s.label}
              </option>
            ))}
          </select>
        </label>
        <label>
          <input
            type="checkbox"
            checked={rules.limit !== null}
            onChange={(e) =>
              setRules({ ...rules, limit: e.target.checked ? { count: 50, unit: "tracks" } : null })
            }
          />
          Limit to
        </label>
        {rules.limit && (
          <>
            <input
              type="number"
              min={1}
              className="smart-number"
              aria-label="Limit"
              value={rules.limit.count}
              onChange={(e) =>
                setRules({ ...rules, limit: { ...rules.limit!, count: Math.max(1, Number(e.target.value) || 1) } })
              }
            />
            <select
              aria-label="Limit unit"
              value={rules.limit.unit}
              onChange={(e) =>
                setRules({ ...rules, limit: { ...rules.limit!, unit: e.target.value as "tracks" | "minutes" | "hours" } })
              }
            >
              <option value="tracks">tracks</option>
              <option value="minutes">minutes</option>
              <option value="hours">hours</option>
            </select>
          </>
        )}
      </div>

      <p className="hint smart-count">
        Matches {matched.length} {matched.length === 1 ? "track" : "tracks"} now
        {matched.length > 0 ? ` (${minutes} min)` : ""}. Re-evaluated every time it is played.
      </p>
      <div className="smart-line">
        <button type="submit" disabled={!name.trim()}>
          Save
        </button>
        <button type="button" onClick={onCancel}>
          Cancel
        </button>
      </div>
    </form>
  );
}

function RuleRow({
  rule,
  onChange,
  onRemove,
}: {
  rule: SmartRule;
  onChange: (rule: SmartRule) => void;
  onRemove: () => void;
}) {
  const kind = kindOf(rule.field);
  return (
    <div className="smart-rule">
      <select
        aria-label="Field"
        value={rule.field}
        onChange={(e) => {
          const field = e.target.value as SmartField;
          // A field of another kind takes that kind's first operator and value.
          onChange(kindOf(field) === kind ? { ...rule, field } : ruleFor(field));
        }}
      >
        {FIELDS.map((f) => (
          <option key={f.field} value={f.field}>
            {f.label}
          </option>
        ))}
      </select>
      <select aria-label="Condition" value={rule.op} onChange={(e) => onChange({ ...rule, op: e.target.value as SmartOp })}>
        {OPS[kind].map((o) => (
          <option key={o.op} value={o.op}>
            {o.label}
          </option>
        ))}
      </select>
      {kind === "text" ? (
        <input
          type="text"
          aria-label="Value"
          value={String(rule.value)}
          placeholder={rule.field === "format" ? "flac" : ""}
          onChange={(e) => onChange({ ...rule, value: e.target.value })}
        />
      ) : rule.op === "never" ? null : (
        <>
          <input
            type="number"
            className="smart-number"
            aria-label="Value"
            value={Number(rule.value)}
            onChange={(e) => onChange({ ...rule, value: Number(e.target.value) })}
          />
          {rule.op === "between" && (
            <>
              and
              <input
                type="number"
                className="smart-number"
                aria-label="Upper value"
                value={Number(rule.value2 ?? rule.value)}
                onChange={(e) => onChange({ ...rule, value2: Number(e.target.value) })}
              />
            </>
          )}
        </>
      )}
      <button type="button" className="remove" aria-label="Remove rule" onClick={onRemove}>
        &times;
      </button>
    </div>
  );
}
