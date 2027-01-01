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
const LISTS: ReadonlySet<string> = new Set(["anyOf", "allOf", "prefixItems"]);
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
  const made: Node = {};
  for (const [key, value] of Object.entries(node)) {
    if (ONE.has(key) && isNode(value)) made[key] = strict(value, root);
    else if (LISTS.has(key) && Array.isArray(value)) {
      made[key] = value.map((one) => (isNode(one) ? strict(one, root) : one));
    } else if (NAMED.has(key) && isNode(value)) {
      const all = Object.entries(value).map(([name, one]) => [name, isNode(one) ? strict(one, root) : one]);
      made[key] = Object.fromEntries(all);
    } else made[key] = value;
  }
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
  const node = resolved(schema, root);
  if (!node) return value;
  if (Array.isArray(value)) {
    return value.map((one) => withoutNulls(one, node["items"], root));
  }
  if (!isNode(value)) return value;
  const any = node["anyOf"] ?? node["oneOf"];
  if (Array.isArray(any)) {
    const fits = any.find((one) => isFor(value, resolved(one, root), root));
    if (fits) return withoutNulls(value, fits, root);
  }
  const properties = isNode(node["properties"]) ? node["properties"] : {};
  const required = Array.isArray(node["required"]) ? node["required"] : [];
  const kept = Object.entries(value).filter(([name, one]) => {
    const isAdded = one === null && name in properties && !required.includes(name);
    return !isAdded || takesNull(properties[name], root);
  });
  return Object.fromEntries(
    kept.map(([name, one]) => [name, withoutNulls(one, properties[name] ?? node["additionalProperties"], root)]),
  );
}

/** Whether `schema` is the one of several that the object `value` was written for. */
function isFor(value: Node, schema: Node | undefined, root: JsonSchema): boolean {
  if (!schema || !isNode(schema["properties"])) return false;
  const properties = Object.entries(schema["properties"]);
  return (
    Object.keys(value).every((name) => properties.some(([other]) => other === name)) &&
    properties.every(([name, one]) => {
      const inner = resolved(one, root);
      return name in value && (inner?.["const"] === undefined || inner["const"] === value[name]);
    })
  );
}
