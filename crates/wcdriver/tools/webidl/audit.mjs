import { createRequire } from "node:module";
import { mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";

const require = createRequire(import.meta.url);
const requireMember = new Set(["attribute", "operation", "const"]);
const flagNames = ["SecureContext", "CrossOriginIsolated", "IsolatedContext"];
const sinks = new Set(["interface", "namespace", "callback interface"]);

function attrs(definition, name) {
  return definition.extAttrs.find(attribute => attribute.name === name);
}

function values(attribute) {
  const rhs = attribute?.rhs;
  if (!rhs) return [];
  return Array.isArray(rhs.value) ? rhs.value.map(item => item.value) : [rhs.value];
}

function exposure(definition, defaultExposed) {
  const gate = attrs(definition, "Exposed");
  if (!gate) return defaultExposed;
  const scopes = values(gate);
  return scopes.includes("Window") || scopes.includes("*") || gate.rhs?.type === "*";
}

function gates(definition) {
  return flagNames.filter(name => attrs(definition, name));
}

function compact(definitions) {
  const byPlacement = new Map();
  for (const row of definitions) {
    const id = [row.global, row.placement, row.key, row.expected].join(":");
    const former = byPlacement.get(id);
    if (!former) {
      byPlacement.set(id, { ...row, sources: [row.source], alternatives: [row.gates] });
    } else {
      if (!former.sources.includes(row.source)) former.sources.push(row.source);
      if (!former.alternatives.some(alternative => alternative.join() === row.gates.join())) {
        former.alternatives.push(row.gates);
      }
    }
  }
  return [...byPlacement.values()].map(({ source, gates, ...row }) => row);
}

function addCollection(rows, member, row) {
  const map = member.type === "maplike";
  const set = member.type === "setlike";
  if (member.async) {
    rows.push({ ...row, key: "@@asyncIterator", expected: "method" });
    if (member.idlType.length === 2) {
      for (const key of ["entries", "keys", "values"]) rows.push({ ...row, key, expected: "method" });
    }
    return;
  }
  if (map || set) rows.push({ ...row, key: "size", expected: "property" });
  const keys = ["@@iterator", "entries", "keys", "values", "forEach"];
  if (map || set) keys.push("has");
  if (map) keys.push("get");
  if ((map || set) && !member.readonly) keys.push(map ? "set" : "add", "clear", "delete");
  for (const key of keys) rows.push({ ...row, key, expected: "method" });
}

const samples = {
  Window: "window",
  WindowProxy: "window",
  Navigator: "window.navigator",
  Location: "window.location",
  History: "window.history",
  Performance: "window.performance",
  Screen: "window.screen",
  Storage: "window.localStorage",
  VisualViewport: "window.visualViewport",
  EventTarget: "document",
  Node: 'document.createElement("div")',
  Document: "document",
  HTMLDocument: "document",
  NodeList: 'document.querySelectorAll("html")',
  HTMLCollection: "document.children",
  DocumentFragment: "document.createDocumentFragment()",
  XMLDocument: 'document.implementation.createDocument(null, "root")',
  DOMImplementation: "document.implementation",
  DocumentType: "document.doctype",
  Element: 'document.createElement("div")',
  HTMLElement: 'document.createElement("div")',
  HTMLUnknownElement: 'document.createElement("unknownplaceholder")',
  Attr: 'document.createAttribute("foo")',
  CharacterData: 'document.createTextNode("x")',
  Text: 'document.createTextNode("x")',
  Comment: 'document.createComment("x")',
  NamedNodeMap: "document.documentElement.attributes",
  DOMTokenList: "document.documentElement.classList",
  DOMStringMap: "document.documentElement.dataset",
  StyleSheet: 'document.getElementById("audit-style").sheet',
  CSSStyleSheet: 'document.getElementById("audit-style").sheet',
  StyleSheetList: "document.styleSheets",
  CSSRuleList: 'document.getElementById("audit-style").sheet.cssRules',
  CSSRule: 'document.getElementById("audit-style").sheet.cssRules[0]',
  CSSStyleRule: 'document.getElementById("audit-style").sheet.cssRules[0]',
  CSSGroupingRule: 'document.getElementById("audit-style").sheet.cssRules[1]',
  CSSConditionRule: 'document.getElementById("audit-style").sheet.cssRules[1]',
  CSSMediaRule: 'document.getElementById("audit-style").sheet.cssRules[1]',
  MediaList: 'document.getElementById("audit-style").sheet.cssRules[1].media',
  CSSStyleDeclaration: "document.documentElement.style",
  CSSStyleProperties: "document.documentElement.style",
  DOMRect: "document.documentElement.getBoundingClientRect()",
  DOMRectReadOnly: "document.documentElement.getBoundingClientRect()",
  DOMRectList: "document.documentElement.getClientRects()",
  DOMQuads: "document.documentElement.getBoxQuads()",
  SVGElement: 'document.createElementNS("http://www.w3.org/2000/svg", "svg")',
  SVGGraphicsElement: 'document.createElementNS("http://www.w3.org/2000/svg", "svg")',
  CanvasRenderingContext2D: 'document.createElement("canvas").getContext("2d")',
  MediaQueryList: 'window.matchMedia("all")',
  Range: "document.createRange()",
  AbstractRange: "document.createRange()",
  Selection: "window.getSelection()",
  ShadowRoot: 'document.createElement("div").attachShadow({mode: "open"})',
  TreeWalker: "document.createTreeWalker(document.documentElement)",
  NodeIterator: "document.createNodeIterator(document.documentElement)",
  TextMetrics: 'document.createElement("canvas").getContext("2d").measureText("x")',
  FontFaceSet: "document.fonts",
  CustomElementRegistry: "window.customElements",
  HighlightRegistry: "window.CSS.highlights",
};

const htmlTags = {
  Anchor: "a", Area: "area", Audio: "audio", Base: "base", Body: "body", BR: "br",
  Button: "button", Canvas: "canvas", Data: "data", DataList: "datalist", Details: "details",
  Dialog: "dialog", Directory: "dir", Div: "div", DList: "dl", Embed: "embed",
  FieldSet: "fieldset", Font: "font", Form: "form", Frame: "frame", FrameSet: "frameset",
  Head: "head", Heading: "h1", HR: "hr", Html: "html", IFrame: "iframe", Image: "img",
  Input: "input", Label: "label", Legend: "legend", LI: "li", Link: "link", Map: "map",
  Marquee: "marquee", Media: "video", Menu: "menu", Meta: "meta", Meter: "meter",
  Mod: "ins", Object: "object", OList: "ol", OptGroup: "optgroup", Option: "option",
  Output: "output", Paragraph: "p", Param: "param", Picture: "picture", Pre: "pre",
  Progress: "progress", Quote: "q", Script: "script", Select: "select", Slot: "slot", Source: "source",
  Span: "span", Style: "style", Table: "table", TableCaption: "caption", TableCell: "td",
  TableCol: "col", TableRow: "tr", TableSection: "tbody", Template: "template",
  TextArea: "textarea", Time: "time", Title: "title", Track: "track", UList: "ul", Video: "video",
};
for (const [name, tag] of Object.entries(htmlTags)) {
  samples["HTML" + name + "Element"] = `document.createElement(${JSON.stringify(tag)})`;
}
const svgTags = {
  A: "a", Circle: "circle", ClipPath: "clipPath", Defs: "defs", Desc: "desc", Ellipse: "ellipse",
  Filter: "filter", ForeignObject: "foreignObject", G: "g", Geometry: "rect", Gradient: "linearGradient",
  Image: "image", Line: "line", LinearGradient: "linearGradient", Marker: "marker", Mask: "mask",
  Path: "path", Pattern: "pattern", Polygon: "polygon", Polyline: "polyline", RadialGradient: "radialGradient",
  Rect: "rect", Script: "script", Stop: "stop", Style: "style", SVG: "svg", Switch: "switch",
  Symbol: "symbol", Text: "text", TextContent: "text", TextPath: "textPath", TextPositioning: "text",
  Title: "title", TSpan: "tspan", Use: "use", View: "view",
};
for (const [name, tag] of Object.entries(svgTags)) {
  samples["SVG" + name + "Element"] =
    `document.createElementNS("http://www.w3.org/2000/svg", ${JSON.stringify(tag)})`;
}

function generate(root, output) {
  root = resolve(root);
  output = resolve(output);
  mkdirSync(output, { recursive: true });
  const parser = require(join(root, "resources", "webidl2", "lib", "webidl2.js"));
  const idlFiles = readdirSync(join(root, "interfaces")).filter(name => name.endsWith(".idl")).sort();
  const definitions = [];
  for (const source of idlFiles) {
    const content = readFileSync(join(root, "interfaces", source), "utf8");
    for (const definition of parser.parse(content, { source })) definitions.push({ definition, source });
  }
  const byName = Map.groupBy(definitions.filter(({ definition }) => definition.name), row => row.definition.name);
  const includes = Map.groupBy(definitions.filter(({ definition }) => definition.type === "includes"), row => row.definition.target);
  const exclusions = {
    nonWindow: [],
    uncertainExposure: [],
    declaredWithoutGlobal: [],
    unnamedMembers: {},
  };
  const rows = [];
  for (const [name, declarations] of byName) {
    const bundles = declarations.filter(({ definition }) => sinks.has(definition.type));
    const mains = bundles.filter(({ definition }) => !definition.partial);
    if (!mains.length) continue;
    const exposed = mains.filter(({ definition }) => exposure(definition, false));
    if (!exposed.length) {
      const exclusionsKey = mains.some(({ definition }) => attrs(definition, "Exposed")) ?
        "nonWindow" : "uncertainExposure";
      exclusions[exclusionsKey].push(name);
      continue;
    }
    for (const main of exposed) {
      const { definition: base, source } = main;
      const legacyNamespace = values(attrs(base, "LegacyNamespace"))[0];
      const global = legacyNamespace ? legacyNamespace + "." + name : name;
      const callback = base.type === "callback interface";
      const noInterfaceObject = Boolean(attrs(base, "LegacyNoInterfaceObject")) ||
        callback && !base.members.some(member => member.type === "const");
      const baseRow = { interface: name, global, source, gates: gates(base), noInterfaceObject };
      if (noInterfaceObject) {
        exclusions.declaredWithoutGlobal.push(global);
      } else {
        const expectsObject = base.type !== "interface";
        rows.push({ ...baseRow, key: global, placement: "global", expected: expectsObject ? "object" : "function",
          kind: base.type });
        for (const alias of values(attrs(base, "LegacyWindowAlias"))) {
          rows.push({ ...baseRow, global: alias, key: alias, placement: "global", expected: "function",
            kind: "legacy alias" });
        }
        for (const factory of values(attrs(base, "LegacyFactoryFunction"))) {
          rows.push({ ...baseRow, global: factory, key: factory, placement: "global", expected: "function",
            kind: "legacy factory" });
        }
      }
      const fragments = [
        main,
        ...bundles.filter(({ definition }) => definition.partial && definition.type === base.type),
        ...(includes.get(name) ?? []).flatMap(({ definition }) => byName.get(definition.includes) ?? [])
          .filter(({ definition }) => definition.type === "interface mixin"),
      ];
      for (const { definition: fragment, source } of fragments) {
        if (!exposure(fragment, true)) continue;
        for (const member of fragment.members) {
          if (!exposure(member, true) || callback && member.type !== "const") continue;
          const placement = base.type === "namespace" || base.type === "callback interface" ||
            member.special === "static" ? "static" :
            attrs(base, "Global") || attrs(member, "LegacyUnforgeable") ? "instance" : "prototype";
          const row = { ...baseRow, source, placement, kind: member.type,
            gates: [...new Set([...gates(base), ...gates(fragment), ...gates(member)])].sort() };
          if (["iterable", "maplike", "setlike"].includes(member.type)) {
            addCollection(rows, member, row);
            continue;
          }
          if (member.special === "stringifier") {
            rows.push({ ...row, key: "toString", expected: "method", kind: "stringifier" });
            if (!member.name) continue;
          }
          if (!requireMember.has(member.type)) {
            exclusions.unnamedMembers[member.type] = (exclusions.unnamedMembers[member.type] ?? 0) + 1;
            continue;
          }
          if (!member.name) {
            const kind = member.special || member.type;
            exclusions.unnamedMembers[kind] = (exclusions.unnamedMembers[kind] ?? 0) + 1;
            continue;
          }
          const expected = member.type === "operation" ? "method" : "property";
          rows.push({ ...row, key: member.name, expected });
          if (member.type === "const" && base.type === "interface" && !noInterfaceObject) {
            rows.push({ ...row, key: member.name, expected, placement: "static" });
          }
        }
      }
    }
  }

  const cases = compact(rows).sort((a, b) =>
    a.global.localeCompare(b.global) || a.placement.localeCompare(b.placement) || a.key.localeCompare(b.key));
  const preamble = readFileSync(new URL("./probe.js", import.meta.url), "utf8");
  const writeJson = (name, data) => writeFileSync(join(output, name), JSON.stringify(data, null, 2) + "\n");
  writeJson("expected.json", { idlFiles, exclusions, cases });
  const files = [];
  const batchSize = 250;
  for (let first = 0; first < cases.length; first += batchSize) {
    const last = first + batchSize;
    const batch = cases.slice(first, last).map(row =>
      [row.interface, row.global, row.key, row.placement, row.expected, row.noInterfaceObject]);
    const sampleNames = new Set(batch.map(row => row[0]));
    const sampleFactories = Object.entries(samples).filter(([name]) => sampleNames.has(name))
      .map(([name, expression]) => `${JSON.stringify(name)}: () => (${expression})`).join(",\n");
    const file = join(output, `audit-${files.length.toString().padStart(3, "0")}.html`);
    writeFileSync(file, `<!DOCTYPE html>
<meta charset="utf-8">
<title>Web IDL surface audit</title>
<style id="audit-style">html {color: black} @media all { html { background: white } }</style>
<script src="/resources/testharness.js"></script>
<script>
${preamble}
probeCases(${first},${JSON.stringify(batch)},{
${sampleFactories}
});
</script>`);
    files.push(file);
  }
  writeFileSync(join(output, "files.list"), files.join("\n") + "\n");
  console.log(`${idlFiles.length} IDL files, ${cases.length} surface checks, ${files.length} probe pages`);
}

function resultRecords(workerOutput) {
  const records = [];
  for (const line of workerOutput.split("\n")) {
    const marker = line.indexOf("\x1eO ");
    const text = marker === -1 ? line : line.slice(marker + 3);
    if (text.startsWith("{")) {
      const obj = JSON.parse(text);
      for (const { message } of obj.subtests ?? []) records.push(...payload(message));
    } else if (text.includes("assert_unreached: WCIDL ")) {
      records.push(...payload(text));
    }
  }
  return records;
}

function payload(text) {
  const boundary = "assert_unreached: WCIDL ";
  const start = text.indexOf(boundary);
  if (start === -1) return [];
  const json = text.slice(start + boundary.length).replace(/ Reached unreachable code$/, "");
  return [JSON.parse(json)];
}

function summarize(output, log) {
  const { cases } = JSON.parse(readFileSync(join(output, "expected.json")));
  const records = resultRecords(readFileSync(log, "utf8"));
  const observed = new Map();
  for (const { first, environment, results } of records) {
    for (const [index, result] of results.entries()) {
      const ordinal = first + index;
      if (observed.has(ordinal)) throw new Error(`duplicate result ${ordinal}`);
      observed.set(ordinal, { ordinal, environment, result });
    }
  }
  if (observed.size !== cases.length) {
    throw new Error(`expected ${cases.length} unique results, observed ${observed.size}`);
  }
  function gateStatus(alternatives, environment) {
    if (alternatives.some(gates => gates.length === 0)) return "unconditional";
    if (alternatives.some(gates => gates.every(gate => environment[gate] === true))) {
      return "conditional-active";
    }
    if (alternatives.every(gates => gates.some(gate => environment[gate] === false))) {
      return "conditional-inactive";
    }
    return "conditional-unresolved";
  }
  function classify(row, result) {
    const [standard, instance] = result;
    if (row.placement === "global") return standard;
    if (standard === "own" || standard === "inherit" || standard === "proxy") return standard;
    if (instance === "own" || instance === "inherit" || instance === "proxy") return "instance-only";
    if (standard === "error" || instance === "error") return "error";
    if (standard === "absent" || instance === "absent") return "absent";
    if (standard === "wrong-type" || instance === "wrong-type") return "wrong-type";
    return "no-holder";
  }
  const coverage = cases.map((row, ordinal) => {
    const observation = observed.get(ordinal);
    if (!observation) throw new Error(`missing result ${ordinal}`);
    const { environment, result } = observation;
    return { ...row, gate: gateStatus(row.alternatives, environment), status: classify(row, result),
      standard: result[0], instance: result[1] };
  });
  const counts = {};
  for (const { placement, gate, status } of coverage) {
    const kind = placement === "global" ? "global" : "member";
    counts[kind] ??= {};
    counts[kind][gate] ??= {};
    counts[kind][gate][status] = (counts[kind][gate][status] ?? 0) + 1;
  }
  const environment = records[0]?.environment;
  writeFileSync(join(output, "coverage.json"), JSON.stringify({ environment, counts, coverage }, null, 2) + "\n");
  writeFileSync(join(output, "coverage.tsv"), [
    "gate\tstatus\tinterface\tplacement\tkey\texpected\tstandard\tinstance\tsources",
    ...coverage.map(row => [row.gate, row.status, row.global, row.placement, row.key,
      row.expected, row.standard, row.instance, row.sources.join(",")].join("\t")),
  ].join("\n") + "\n");
  console.log(JSON.stringify({ environment, counts, rows: coverage.length, probes: records.length }, null, 2));
}

const [verb, first, second] = process.argv.slice(2);
if (verb === "generate" && first && second) {
  generate(first, second);
} else if (verb === "summarize" && first && second) {
  summarize(first, second);
} else {
  throw new Error(`Usage: node ${basename(process.argv[1])} generate WPT_ROOT OUT_DIR\n` +
    `       node ${basename(process.argv[1])} summarize OUT_DIR WORKER_LOG_OR_JSONL`);
}
