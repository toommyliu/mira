import { Checkbox, CheckboxGroup, CheckboxIndicator } from "@ui-sdk/solid/checkbox";
import {
  Field,
  FieldDescription,
  FieldError,
  FieldLabel,
  FieldLegend,
  FieldSet,
} from "@ui-sdk/solid/field";
import { Input, createInputController } from "@ui-sdk/solid/input";
import { Textarea } from "@ui-sdk/solid/textarea";
import { For, Match, Show, Switch, createEffect, createSignal } from "solid-js";

import type { InputField } from "./api.ts";
import type { InputValue, Values } from "./commands.ts";
import { Select } from "./select.tsx";
import { Icon } from "./ui.tsx";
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
          <FieldSet class="field-group">
            <Show when={group.name}>
              {(name) => <FieldLegend class="field-legend">{name()}</FieldLegend>}
            </Show>
            <For each={group.fields}>
              {(field) => (
                <ScriptInput
                  field={field}
                  value={props.values[field.key]}
                  onChange={(value) => props.onChange(field.key, value)}
                />
              )}
            </For>
          </FieldSet>
        )}
      </For>
    </div>
  );
}

function ScriptInput(props: {
  field: InputField;
  value: InputValue | undefined;
  onChange: (value: InputValue) => void;
}) {
  const [touched, setTouched] = createSignal(false);
  const error = () => (touched() ? invalid(props.field, props.value) : null);
  const text = () => (typeof props.value === "string" ? props.value : "");
  const list = () => (typeof props.value === "object" && props.value !== null ? props.value : []);
  const required = () => {
    const field = props.field;
    return field.kind === "text" || field.kind === "multiText" ? field.required : true;
  };
  return (
    <Field
      class="field"
      invalid={error() !== null}
      onFocusOut={(event) => {
        const to = event.relatedTarget;
        if (!(to instanceof Node && event.currentTarget.contains(to))) setTouched(true);
      }}
    >
      <Show when={props.field.kind !== "boolean" && props.field.kind !== "select"}>
        <FieldLabel class="field-label">
          {props.field.label}
          <Show when={!required()}>
            <span class="muted"> · optional</span>
          </Show>
        </FieldLabel>
      </Show>
      <Switch>
        <Match when={props.field.kind === "text"}>
          <Input
            class="input"
            required={required()}
            value={text()}
            onValueChange={(value) => props.onChange(value)}
          />
        </Match>
        <Match when={props.field.kind === "multiText"}>
          <Textarea
            class="input"
            rows={3}
            required={required()}
            value={list().join("\n")}
            onValueChange={(value) => props.onChange(value.split("\n"))}
          />
        </Match>
        <Match when={props.field.kind === "number" ? props.field : null}>
          {(field) => <NumberInput field={field()} value={props.value} onChange={props.onChange} />}
        </Match>
        <Match when={props.field.kind === "boolean"}>
          <div class="check">
            <Checkbox
              class="checkbox"
              checked={props.value === true}
              onCheckedChange={(checked) => props.onChange(checked === true)}
            >
              <CheckboxIndicator class="checkbox-mark">
                <Icon name="check" />
              </CheckboxIndicator>
            </Checkbox>
            <FieldLabel>{props.field.label}</FieldLabel>
          </div>
        </Match>
        <Match when={props.field.kind === "select" ? props.field : null}>
          {(field) => (
            <Select
              label={field().label}
              value={text()}
              options={field().options.map((option) => ({ value: option, label: option }))}
              onChange={props.onChange}
              invalid={error() !== null}
            />
          )}
        </Match>
        <Match when={props.field.kind === "multiSelect" ? props.field : null}>
          {(field) => (
            <CheckboxGroup
              class="checks"
              value={[...list()]}
              onValueChange={(value) => props.onChange(value)}
            >
              <For each={field().options}>
                {(option) => (
                  <label class="check">
                    <Checkbox class="checkbox" value={option}>
                      <CheckboxIndicator class="checkbox-mark">
                        <Icon name="check" />
                      </CheckboxIndicator>
                    </Checkbox>
                    <span>{option}</span>
                  </label>
                )}
              </For>
            </CheckboxGroup>
          )}
        </Match>
      </Switch>
      <Show when={props.field.description}>
        {(text) => <FieldDescription class="field-note">{text()}</FieldDescription>}
      </Show>
      <Show when={error()}>
        {(text) => (
          <FieldError class="field-error" match>
            {text()}
          </FieldError>
        )}
      </Show>
    </Field>
  );
}

const numberOf = (text: string) => (text === "" ? null : Number(text));

function NumberInput(props: {
  field: Extract<InputField, { kind: "number" }>;
  value: InputValue | undefined;
  onChange: (value: InputValue) => void;
}) {
  const input = createInputController();
  createEffect(
    () => props.value ?? null,
    (value) => {
      if (numberOf(input.getValue()) !== value) input.setValue(String(value ?? ""));
    },
  );
  return (
    <Input
      class="input tnum"
      type="number"
      required
      controller={input}
      inputmode={props.field.integer ? "numeric" : "decimal"}
      step={props.field.integer ? 1 : "any"}
      min={props.field.min ?? undefined}
      max={props.field.max ?? undefined}
      onValueChange={(value, details) => {
        if (details.source !== "programmatic") props.onChange(numberOf(value));
      }}
    />
  );
}
