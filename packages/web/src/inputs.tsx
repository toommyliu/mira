import { Checkbox, CheckboxIndicator } from "@ui-sdk/solid/checkbox";
import { For, Match, Show, Switch, createSignal } from "solid-js";

import type { InputField } from "./api.ts";
import type { InputValue, Values } from "./commands.ts";
import { Icon, flag } from "./ui.tsx";
import { invalid } from "./values.ts";

type Group = { name: string | null; fields: InputField[] };

function grouped(fields: readonly InputField[]): Group[] {
  const groups: Group[] = [];
  for (const field of fields) {
    const last = groups.at(-1);
    if (last !== undefined && last.name === field.group) last.fields.push(field);
    else groups.push({ name: field.group, fields: [field] });
  }
  return groups;
}

export function InputFields(props: {
  fields: readonly InputField[];
  values: Values;
  onChange: (key: string, value: InputValue) => void;
}) {
  return (
    <div class="fields">
      <For each={grouped(props.fields)}>
        {(group) => (
          <fieldset class="field-group">
            <Show when={group.name}>
              {(name) => <legend class="field-legend">{name()}</legend>}
            </Show>
            <For each={group.fields}>
              {(field) => (
                <Field
                  field={field}
                  value={props.values[field.key]}
                  onChange={(value) => props.onChange(field.key, value)}
                />
              )}
            </For>
          </fieldset>
        )}
      </For>
    </div>
  );
}

function Field(props: {
  field: InputField;
  value: InputValue | undefined;
  onChange: (value: InputValue) => void;
}) {
  const [touched, setTouched] = createSignal(false);
  const id = () => `input-${props.field.key}`;
  const error = () => (touched() ? invalid(props.field, props.value) : null);
  const text = () => (typeof props.value === "string" ? props.value : "");
  const list = () => (typeof props.value === "object" && props.value !== null ? props.value : []);
  const optional = () => {
    const field = props.field;
    return (field.kind === "text" || field.kind === "multiText") && !field.required;
  };
  return (
    <div class="field" data-invalid={error() === null ? undefined : ""}>
      <Show when={props.field.kind !== "boolean"}>
        <label class="field-label" for={id()}>
          {props.field.label}
          <Show when={optional()}>
            <span class="muted"> · optional</span>
          </Show>
        </label>
      </Show>
      <Switch>
        <Match when={props.field.kind === "text"}>
          <input
            id={id()}
            class="input"
            value={text()}
            aria-invalid={flag(error() !== null)}
            onInput={(event) => props.onChange(event.currentTarget.value)}
            onBlur={() => setTouched(true)}
          />
        </Match>
        <Match when={props.field.kind === "multiText"}>
          <textarea
            id={id()}
            class="input"
            rows={3}
            value={list().join("\n")}
            aria-invalid={flag(error() !== null)}
            onInput={(event) => props.onChange(event.currentTarget.value.split("\n"))}
            onBlur={() => setTouched(true)}
          />
        </Match>
        <Match when={props.field.kind === "number" ? props.field : null}>
          {(field) => (
            <input
              id={id()}
              class="input tnum"
              type="number"
              inputmode={field().integer ? "numeric" : "decimal"}
              step={field().integer ? 1 : "any"}
              min={field().min ?? undefined}
              max={field().max ?? undefined}
              value={
                typeof props.value === "number" && !Number.isNaN(props.value) ? props.value : ""
              }
              aria-invalid={flag(error() !== null)}
              onInput={(event) => {
                const raw = event.currentTarget.value;
                props.onChange(raw === "" ? null : Number(raw));
              }}
              onBlur={() => setTouched(true)}
            />
          )}
        </Match>
        <Match when={props.field.kind === "boolean"}>
          <label class="check">
            <Checkbox
              class="checkbox"
              checked={props.value === true}
              onCheckedChange={(checked) => props.onChange(checked === true)}
            >
              <CheckboxIndicator class="checkbox-mark">
                <Icon name="check" />
              </CheckboxIndicator>
            </Checkbox>
            <span>{props.field.label}</span>
          </label>
        </Match>
        <Match when={props.field.kind === "select" ? props.field : null}>
          {(field) => (
            <select
              id={id()}
              class="input"
              aria-invalid={flag(error() !== null)}
              onChange={(event) => props.onChange(event.currentTarget.value)}
              onBlur={() => setTouched(true)}
            >
              <Show when={!field().options.includes(text())}>
                <option value="" disabled hidden selected />
              </Show>
              <For each={field().options}>
                {(option) => (
                  <option value={option} selected={option === text()}>
                    {option}
                  </option>
                )}
              </For>
            </select>
          )}
        </Match>
        <Match when={props.field.kind === "multiSelect" ? props.field : null}>
          {(field) => (
            <div class="checks" role="group" aria-label={field().label}>
              <For each={field().options}>
                {(option) => (
                  <label class="check">
                    <Checkbox
                      class="checkbox"
                      checked={list().includes(option)}
                      onCheckedChange={(checked) =>
                        props.onChange(
                          field().options.filter((each) =>
                            each === option ? checked === true : list().includes(each),
                          ),
                        )
                      }
                    >
                      <CheckboxIndicator class="checkbox-mark">
                        <Icon name="check" />
                      </CheckboxIndicator>
                    </Checkbox>
                    <span>{option}</span>
                  </label>
                )}
              </For>
            </div>
          )}
        </Match>
      </Switch>
      <Show when={props.field.description}>{(text) => <p class="field-note">{text()}</p>}</Show>
      <Show when={error()}>{(text) => <p class="field-error">{text()}</p>}</Show>
    </div>
  );
}
