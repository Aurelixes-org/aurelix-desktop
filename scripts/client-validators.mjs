import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import Ajv2020 from "ajv/dist/2020.js";
import addFormats from "ajv-formats";
import standalone from "ajv/dist/standalone/index.js";
const bundle = JSON.parse(
  readFileSync(new URL("../contracts/client-schemas.json", import.meta.url)),
);
function allowUnknownProperties(schema) {
  if (Array.isArray(schema)) return schema.map(allowUnknownProperties);
  if (!schema || typeof schema !== "object") return schema;
  const next = {};
  for (const [key, value] of Object.entries(schema)) {
    if (key === "additionalProperties" && value === false) continue;
    next[key] = allowUnknownProperties(value);
  }
  return next;
}

const ajv = new Ajv2020({ strict: false, code: { source: true, esm: true } });
addFormats(ajv);
const schemas = ["clientAccountSummarySchema", "clientDeviceListSchema"];
for (const key of schemas) ajv.addSchema(allowUnknownProperties(bundle.$defs[key]), key);
const code = standalone.default(
  ajv,
  Object.fromEntries(schemas.map((key) => [key, key])),
);
mkdirSync(new URL("../src/contracts/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("../src/contracts/validators.js", import.meta.url),
  code
    .replace(/require\("([^"]+)"\)/g, (_, path) => {
      if (!path.startsWith("ajv")) throw new Error(path);
      return path.includes("formats") ? "formatsModule" : "unicodeModule";
    })
    .replace(
      /^/,
      'import * as formatsRaw from "ajv-formats/dist/formats.js";\nimport * as unicodeRaw from "ajv/dist/runtime/ucs2length.js";\nconst formatsModule = formatsRaw.fullFormats ? formatsRaw : formatsRaw.default;\nconst unicodeModule = typeof unicodeRaw.default === "function" ? unicodeRaw : (unicodeRaw.default ?? unicodeRaw);\n',
    ),
);

function ts(schema) {
  if (Object.hasOwn(schema, "const")) return JSON.stringify(schema.const);
  if (schema.enum)
    return schema.enum.map((value) => JSON.stringify(value)).join(" | ");
  if (schema.anyOf || schema.oneOf)
    return (schema.anyOf ?? schema.oneOf).map(ts).join(" | ");
  if (Array.isArray(schema.type))
    return schema.type.map((type) => ts({ ...schema, type })).join(" | ");
  switch (schema.type) {
    case "object":
      return (
        "{" +
        Object.entries(schema.properties ?? {})
          .map(
            ([name, property]) =>
              JSON.stringify(name) +
              (schema.required?.includes(name) ? "" : "?") +
              ":" +
              ts(property),
          )
          .join(";") +
        "}"
      );
    case "array":
      return "Array<" + ts(schema.items) + ">";
    case "integer":
    case "number":
      return "number";
    case "boolean":
    case "string":
    case "null":
      return schema.type;
    default:
      throw new Error("Unsupported schema: " + JSON.stringify(schema));
  }
}
const declarations = schemas.map((key, index) => {
  const name = ["Account", "DeviceList"][index];
  return `export type ${name} = ${ts(bundle.$defs[key])};\nexport const ${key}: ((value:unknown) => value is ${name}) & { errors?: unknown };`;
});
mkdirSync(new URL("../src/contracts/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("../src/contracts/validators.d.ts", import.meta.url),
  declarations.join("\n") + "\n",
);
