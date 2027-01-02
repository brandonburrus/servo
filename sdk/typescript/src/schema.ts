// What a function takes, and what an answer looks like, as JSON Schema.

import { InvalidAgentError } from "./errors.ts";

/** A JSON Schema, as an object. */
export type JsonSchema = { readonly [key: string]: unknown };

/**
 * A schema of a library such as Zod, ArkType, or Valibot, which says what it takes as JSON Schema:
 * https://standardschema.dev. Zod does from 4.2 on.
 */
export interface StandardSchema<Input = unknown, Output = Input> {
  readonly "~standard": {
    readonly version: 1;
    readonly vendor: string;
    readonly validate: (value: unknown) => Checked<Output> | Promise<Checked<Output>>;
    readonly types?: { readonly input: Input; readonly output: Output } | undefined;
    readonly jsonSchema: {
      readonly input: (options: { readonly target: "draft-2020-12" }) => Record<string, unknown>;
    };
  };
}

type Checked<Output> =
  | { readonly value: Output; readonly issues?: undefined }
  | { readonly issues: readonly Issue[] };

interface Issue {
  readonly message: string;
  readonly path?: readonly (PropertyKey | { readonly key: PropertyKey })[] | undefined;
}

/** The type of what fits `S`. */
export type OutputOf<S extends StandardSchema> = NonNullable<S["~standard"]["types"]>["output"];

export type AnySchema = JsonSchema | StandardSchema;

function isStandard(schema: AnySchema): schema is StandardSchema {
  return "~standard" in schema;
}

/** `schema` as JSON Schema. `what` has it. */
export function jsonSchemaOf(schema: AnySchema, what: string): JsonSchema {
  if (!isStandard(schema)) return schema;
  const { jsonSchema, vendor } = schema["~standard"];
  if (!jsonSchema) {
    throw new InvalidAgentError(
      `the schema of ${what} cannot be written as JSON Schema by this version of ${vendor}`,
    );
  }
  try {
    const { $schema, title, ...rest } = jsonSchema.input({ target: "draft-2020-12" });
    return rest;
  } catch (error) {
    throw new InvalidAgentError(`the schema of ${what}: ${messageOf(error)}`);
  }
}

/** What `schema` makes of `value`, or what is wrong with that. */
export async function check(
  schema: AnySchema | undefined,
  value: unknown,
): Promise<{ value: unknown } | { errors: { path: string; message: string }[] }> {
  if (!schema || !isStandard(schema)) return { value };
  const checked = await schema["~standard"].validate(value);
  if (!checked.issues) return { value: checked.value };
  const errors = checked.issues.map(({ message, path = [] }) => {
    const names = path.map((part) => String(typeof part === "object" ? part.key : part));
    return { path: names.join("."), message };
  });
  return { errors };
}

export function messageOf(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

type Node = Record<string, unknown>;

function isNode(value: unknown): value is Node {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/** The formats of text that providers know. */
const FORMATS = new Set([
  "date-time",
  "time",
  "date",
  "duration",
  "email",
  "hostname",
  "ipv4",
  "ipv6",
  "uuid",
]);

/** Rules that some providers refuse, and how each is told to the model instead. */
const TOLD: Record<string, (limit: unknown) => string> = {
  minimum: (limit) => `at least ${limit}`,
  maximum: (limit) => `at most ${limit}`,
  exclusiveMinimum: (limit) => `more than ${limit}`,
  exclusiveMaximum: (limit) => `less than ${limit}`,
  multipleOf: (limit) => `a multiple of ${limit}`,
  minLength: (limit) => `at least ${limit} characters`,
  maxLength: (limit) => `at most ${limit} characters`,
  pattern: (limit) => `matching ${limit}`,
  minItems: (limit) => `at least ${limit} items`,
  maxItems: (limit) => `at most ${limit} items`,
};

const ONE: ReadonlySet<string> = new Set(["items", "additionalProperties"]);
const LISTS: ReadonlySet<string> = new Set(["anyOf", "oneOf", "allOf", "prefixItems"]);
const NAMED: ReadonlySet<string> = new Set(["properties", "$defs"]);

/**
 * `schema` as providers take it for an answer: every object names each of its properties and has
 * no others, and nothing in it is a rule that some of them refuse. A property that can be left out
 * can be null instead, which `withoutNulls` takes back.
 */
export function strict(schema: JsonSchema, root = schema): JsonSchema {
  const { title, default: _default, oneOf, ...node } = schema as Node;
  if (oneOf) node["anyOf"] = oneOf;
  if (typeof node["format"] === "string" && !FORMATS.has(node["format"])) delete node["format"];
  const told: string[] = [];
  for (const [rule, words] of Object.entries(TOLD)) {
    const limit = node[rule];
    if (limit === undefined) continue;
    delete node[rule];
    // What every whole number of JavaScript is anyway says nothing.
    if (typeof limit === "number" && Math.abs(limit) === Number.MAX_SAFE_INTEGER) continue;
    told.push(words(limit));
  }
  if (told.length > 0) {
    const about = node["description"] ? `${node["description"]} ` : "";
    node["description"] = `${about}(${told.join(", ")})`;
  }
  const made = within(node, (one) => strict(one, root));
  if (isNode(made["properties"])) {
    const properties = made["properties"];
    const required = new Set(Array.isArray(node["required"]) ? node["required"] : []);
    for (const [name, one] of Object.entries(properties)) {
      if (!required.has(name) && !takesNull(one, root)) {
        properties[name] = { anyOf: [one, { type: "null" }] };
      }
    }
    made["required"] = Object.keys(properties);
    made["additionalProperties"] = false;
  }
  return made;
}

/** The schema that `node` stands for, in `root`. */
function resolved(node: unknown, root: JsonSchema): Node | undefined {
  let at = node;
  for (let depth = 0; depth < 16 && isNode(at) && typeof at["$ref"] === "string"; depth++) {
    const path = at["$ref"].split("/").slice(1);
    at = path.reduce<unknown>((inner, part) => (isNode(inner) ? inner[part] : undefined), root);
  }
  return isNode(at) ? at : undefined;
}

function takesNull(node: unknown, root: JsonSchema): boolean {
  const schema = resolved(node, root);
  if (!schema) return false;
  const { type, anyOf, oneOf, enum: values } = schema;
  if (type === "null" || (Array.isArray(type) && type.includes("null"))) return true;
  if (schema["const"] === null || (Array.isArray(values) && values.includes(null))) return true;
  const any = anyOf ?? oneOf;
  return Array.isArray(any) && any.some((one) => takesNull(one, root));
}

/** `value` without each null that only `strict` allowed, where `schema` is as it was before. */
export function withoutNulls(value: unknown, schema: unknown, root = schema as JsonSchema): unknown {
  const all = alternatives(schema, root);
  const node = all.length > 1 ? all.find((one) => fits(value, one, root)) : all[0];
  if (!node) return value;
  if (Array.isArray(value)) {
    return value.map((one, at) => withoutNulls(one, itemOf(node, at), root));
  }
  if (!isNode(value)) return value;
  const properties = isNode(node["properties"]) ? node["properties"] : {};
  const kept = Object.entries(value).filter(
    ([name, one]) => one !== null || !canBeLeftOut(node, name) || takesNull(properties[name], root),
  );
  return Object.fromEntries(
    kept.map(([name, one]) => [
      name,
      withoutNulls(one, properties[name] ?? node["additionalProperties"], root),
    ]),
  );
}

/** What `schema` can be, with each choice in a choice on its own. */
function alternatives(schema: unknown, root: JsonSchema, depth = 0): Node[] {
  const node = resolved(schema, root);
  if (!node) return [];
  const any = node["anyOf"] ?? node["oneOf"];
  if (!Array.isArray(any) || depth > DEEPEST) return [node];
  return any.flatMap((one) => alternatives(one, root, depth + 1));
}

function itemOf(node: Node, at: number): unknown {
  const first = node["prefixItems"];
  return Array.isArray(first) && at < first.length ? first[at] : node["items"];
}

function canBeLeftOut(node: Node, name: string): boolean {
  const { properties, required } = node;
  return isNode(properties) && name in properties && !(Array.isArray(required) && required.includes(name));
}

/** Whether `value`, which fits one of several schemas once they are strict, was written for `schema`. */
function fits(value: unknown, schema: unknown, root: JsonSchema): boolean {
  if (schema === undefined || typeof schema === "boolean") return schema !== false;
  return alternatives(schema, root).some((node) => {
    const { type, enum: values } = node;
    if (node["const"] !== undefined && node["const"] !== value) return false;
    if (Array.isArray(values) && !values.includes(value)) return false;
    if (type !== undefined && ![type].flat().some((one) => isOf(value, one))) return false;
    if (Array.isArray(value)) return value.every((one, at) => fits(one, itemOf(node, at), root));
    if (!isNode(value) || !isNode(node["properties"])) return true;
    const { properties } = node;
    const isOpen = isNode(node["additionalProperties"]);
    return (
      Object.keys(properties).every((name) => name in value) &&
      Object.entries(value).every(([name, one]) => {
        if (!(name in properties)) return isOpen;
        return (one === null && canBeLeftOut(node, name)) || fits(one, properties[name], root);
      })
    );
  });
}

function isOf(value: unknown, type: unknown): boolean {
  if (type === "null") return value === null;
  if (type === "array") return Array.isArray(value);
  if (type === "object") return isNode(value);
  if (type === "integer") return Number.isInteger(value);
  return typeof value === type;
}

/** How deep one schema is written into another. More than any that is not made to be so. */
const DEEPEST = 16;
/** What an object says of its own. */
const OF_OBJECTS = ["properties", "required", "type", "additionalProperties", "unevaluatedProperties"];

/**
 * `schema` with every object written out in one place. Where the fields of one object are in two
 * schemas, as with `allOf` or with fields beside an `anyOf`, each would forbid those of the other
 * once it is `strict`.
 */
export function plain(schema: JsonSchema, root = schema, depth = 0): JsonSchema {
  if (depth > DEEPEST) return schema;
  let node: Node = { ...schema };
  const { allOf } = node;
  if (Array.isArray(allOf)) {
    const parts = allOf.map((one) => resolved(one, root));
    if (parts.every((one) => one !== undefined && isNode(plain(one, root, depth + 1)["properties"]))) {
      delete node["allOf"];
      node = parts.reduce<Node>((all, one) => both(all, plain(one!, root, depth + 1)), node);
    }
  }
  if (depth === 0 && node["$ref"] !== undefined && !isNode(node["properties"])) {
    // Providers want to see an object there.
    const there = resolved({ $ref: node["$ref"] }, root);
    if (there && there["$ref"] === undefined) {
      delete node["$ref"];
      node = { ...there, ...node };
    }
  }
  if (node["$ref"] !== undefined && isNode(node["properties"])) {
    const there = resolved({ $ref: node["$ref"] }, root);
    delete node["$ref"];
    if (there) return plain(both(there, node), root, depth + 1);
  }
  const key = ["oneOf", "anyOf"].find((one) => Array.isArray(node[one]));
  if (key && isNode(node["properties"])) {
    const own: Node = {};
    for (const name of OF_OBJECTS) {
      if (name in node) own[name] = node[name];
      delete node[name];
    }
    node[key] = (node[key] as unknown[]).map((one) => both(own, resolved(one, root) ?? {}));
  }
  return within(node, (one) => plain(one, root, depth + 1));
}

/** The object that is `one` and `other` at once. */
function both(one: Node, other: Node): Node {
  const required = [one["required"], other["required"]].flatMap((it) => (Array.isArray(it) ? it : []));
  const properties = { ...(one["properties"] as Node), ...(other["properties"] as Node) };
  const { additionalProperties, unevaluatedProperties, ...rest } = { ...one, ...other };
  return { ...rest, type: "object", properties, required: [...new Set(required)] };
}

/** `node` with `change` made to each schema in it. */
function within(node: Node, change: (one: Node) => Node): Node {
  const changed = (one: unknown) => (isNode(one) ? change(one) : one);
  const made: Node = {};
  for (const [key, value] of Object.entries(node)) {
    if (ONE.has(key)) made[key] = changed(value);
    else if (LISTS.has(key) && Array.isArray(value)) made[key] = value.map(changed);
    else if (NAMED.has(key) && isNode(value)) {
      made[key] = Object.fromEntries(Object.entries(value).map(([name, one]) => [name, changed(one)]));
    } else made[key] = value;
  }
  return made;
}
