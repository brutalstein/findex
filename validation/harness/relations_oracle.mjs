// Compiler answers for TypeScript and JavaScript: what every call, reference, base and import binds to.
// Asks the TypeScript checker directly; no index format in between. Reads files only, runs nothing of the repository.
// Usage: node relations_oracle.mjs <folder with node_modules/typescript> <repository> <list of files> <out.json>
import { createRequire } from "node:module";
import fs from "node:fs";
import path from "node:path";

const [, , tools, repoArg, listFile, out] = process.argv;
const ts = createRequire(path.resolve(tools) + "/")("typescript");
const repo = fs.realpathSync(repoArg);
const wanted = new Set(fs.readFileSync(listFile, "utf8").split("\n").filter(Boolean).map((f) => path.join(repo, f)));
const rel = (f) => path.relative(repo, f).split(path.sep).join("/");
const K = ts.SyntaxKind;

// Every tsconfig of the repository is a program; files in none of them get one with plain settings.
const configs = [];
(function walk(dir, depth) {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    if (e.isDirectory() && e.name !== "node_modules" && !e.name.startsWith(".") && depth < 5) walk(path.join(dir, e.name), depth + 1);
    else if (e.isFile() && /^(tsconfig|jsconfig)[\w.-]*\.json$/.test(e.name)) configs.push(path.join(dir, e.name));
  }
})(repo, 0);
configs.sort((a, b) => b.split(path.sep).length - a.split(path.sep).length || a.length - b.length || (a < b ? -1 : 1));
const extra = { noEmit: true, allowJs: true, checkJs: false, skipLibCheck: true, maxNodeModuleJsDepth: 0, composite: false, incremental: false };
const plain = { ...extra, target: ts.ScriptTarget.ESNext, module: ts.ModuleKind.ESNext, moduleResolution: ts.ModuleResolutionKind.Bundler,
  strict: true, jsx: ts.JsxEmit.Preserve, esModuleInterop: true, allowImportingTsExtensions: true, resolveJsonModule: true };
const result = { files: {}, compiler: ts.version };
const left = new Set(wanted);

function lineCol(sf, pos) {
  const { line, character } = sf.getLineAndCharacterOfPosition(pos);
  const start = sf.getPositionOfLineAndCharacter(line, 0);
  return [line + 1, Buffer.byteLength(sf.text.slice(start, start + character), "utf8")];
}
const isFn = (n) => n && (ts.isArrowFunction(n) || ts.isFunctionExpression(n));
const strip = (n) => { while (n && (ts.isParenthesizedExpression(n) || ts.isAsExpression(n) || ts.isSatisfiesExpression(n) || ts.isNonNullExpression(n) || ts.isTypeAssertionExpression(n))) n = n.expression; return n; };
function kindOf(d) {
  switch (d.kind) {
    case K.FunctionDeclaration: return "function";
    case K.MethodDeclaration: case K.MethodSignature: case K.GetAccessor: case K.SetAccessor: return "method";
    case K.Constructor: return "class";
    case K.ClassDeclaration: case K.ClassExpression: return "class";
    case K.InterfaceDeclaration: case K.TypeAliasDeclaration: case K.EnumDeclaration: return "type";
    case K.TypeParameter: return "typeparam";
    case K.ModuleDeclaration: return "namespace";
    case K.SourceFile: return "module";
    case K.Parameter: return "param";
    case K.EnumMember: return "member";
    case K.FunctionExpression: case K.ArrowFunction: return "function";
    case K.VariableDeclaration: { const v = strip(d.initializer); return isFn(v) ? "function" : v && ts.isClassExpression(v) ? "class" : "variable"; }
    case K.PropertyAssignment: case K.PropertyDeclaration: return isFn(strip(d.initializer)) ? "method" : "property";
    case K.BinaryExpression: { const v = strip(d.right); return isFn(v) ? "function" : v && ts.isClassExpression(v) ? "class" : "variable"; }
    case K.PropertyAccessExpression: case K.ElementAccessExpression: case K.Identifier:
      if (d.parent && ts.isBinaryExpression(d.parent) && d.parent.left === d) return kindOf(d.parent);
      return "variable";
    default: return "variable";
  }
}
function nameNode(d) {
  if (d.kind === K.Constructor) d = d.parent;
  const n = ts.getNameOfDeclaration(d);
  if (n) return n;
  if (isFn(d) || ts.isClassExpression(d)) {
    const p = d.parent;
    if (p && (ts.isVariableDeclaration(p) || ts.isPropertyAssignment(p) || ts.isPropertyDeclaration(p))) return p.name;
    if (p && ts.isBinaryExpression(p)) return ts.getNameOfDeclaration(p) ?? p.left;
  }
  return d;
}
function target(d) {
  const sf = d.getSourceFile(), n = nameNode(d);
  const [line, col] = lineCol(sf, n.getStart(sf));
  if (!wanted.has(sf.fileName) || sf.fileName.includes("/node_modules/")) return null;
  return [rel(sf.fileName), line, col, kindOf(d)];
}

function answer(checker, node) {
  let symbol = checker.getSymbolAtLocation(node);
  if (node.parent && ts.isShorthandPropertyAssignment(node.parent)) symbol = checker.getShorthandAssignmentValueSymbol(node.parent);
  if (!symbol) return { status: "unknown" };
  if (symbol.flags & ts.SymbolFlags.Alias) {
    const real = checker.getAliasedSymbol(symbol);
    if (!real.declarations?.length) return { status: "unknown" };
    symbol = real;
  }
  if (checker.isUnknownSymbol?.(symbol)) return { status: "unknown" };
  const found = symbol.declarations ?? [];
  if (!found.length) return { status: "unknown" };
  const inside = found.map(target).filter(Boolean);
  if (!inside.length) return { status: "external" };
  const out = { status: "internal", targets: inside };
  if (inside.some((t) => t[3] === "variable" || t[3] === "param" || t[3] === "property")) {
    const { fixed, via } = behind(checker, symbol, node);
    if (via.length) { out.via = via; out.fixed = fixed; }
    // A name of type `any`: the compiler has the variable, but says nothing about what it holds.
    else if (checker.getTypeAtLocation(node).flags & ts.TypeFlags.Any) out.any = true;
  }
  return out;
}

// What a constant, a property of an object literal or an unpacked name stands for: `const f = g`, `{ f: g }`, `{ f } = m`.
// `fixed` says that nothing can assign it anew; a parameter or a field only says what its declared type names.
function behind(checker, symbol, node) {
  const via = [], seen = new Set();
  let fixed = true;
  const add = (d) => { const t = target(d); if (t && !via.some((v) => String(v) === String(t))) via.push(t); };
  (function follow(s) {
    if (!s || seen.has(s) || seen.size > 12) return;
    seen.add(s);
    if (s.flags & ts.SymbolFlags.Alias) return follow(checker.getAliasedSymbol(s));
    for (const d of s.declarations ?? []) {
      if (seen.size > 1) add(d);
      let value = null;
      if (ts.isVariableDeclaration(d)) { value = d.initializer; if (!(ts.getCombinedNodeFlags(d) & ts.NodeFlags.Const) && seen.size === 1) fixed = false; }
      else if (ts.isPropertyAssignment(d)) value = d.initializer;
      else if (ts.isShorthandPropertyAssignment(d)) { follow(checker.getShorthandAssignmentValueSymbol(d)); continue; }
      else if (ts.isBinaryExpression(d)) value = d.right;
      else if (d.parent && ts.isBinaryExpression(d.parent) && d.parent.left === d) value = d.parent.right;
      else if (ts.isBindingElement(d) && ts.isObjectBindingPattern(d.parent) && !d.dotDotDotToken) {
        const key = d.propertyName ?? d.name;
        if (ts.isIdentifier(key)) follow(checker.getTypeAtLocation(d.parent).getProperty(key.text));
        if (!(ts.getCombinedNodeFlags(d) & ts.NodeFlags.Const) && seen.size === 1) fixed = false;
        continue;
      } else fixed = false;
      value = strip(value);
      if (value && ts.isIdentifier(value)) follow(checker.getSymbolAtLocation(value));
      else if (value && ts.isPropertyAccessExpression(value)) follow(checker.getSymbolAtLocation(value.name));
    }
  })(symbol);
  let call = node.parent;
  while (call && (ts.isPropertyAccessExpression(call) || strip(call) !== call)) call = call.parent;
  if (call && ts.isCallExpression(call) && strip(call.expression) && (strip(call.expression) === node || strip(call.expression).name === node)) {
    const d = checker.getResolvedSignature(call)?.declaration;
    if (d && ["function", "method"].includes(kindOf(d)) && !ts.isCallSignatureDeclaration(d) && !ts.isFunctionTypeNode(d)) for (const one of d.symbol?.declarations ?? [d]) add(one);
  }
  return { fixed, via };
}

// Named functions, methods and classes around a node, innermost first.
function callers(sf, node) {
  const chain = [];
  for (let n = node.parent; n; n = n.parent) {
    let d = null;
    if (ts.isFunctionDeclaration(n) || ts.isMethodDeclaration(n) || ts.isConstructorDeclaration(n) || ts.isGetAccessor(n) || ts.isSetAccessor(n)
      || ts.isClassDeclaration(n) || ts.isClassExpression(n)) d = n;
    else if (isFn(n)) {
      let p = n.parent;
      while (p && strip(p) === n) p = p.parent;
      if (p && (ts.isVariableDeclaration(p) || ts.isPropertyAssignment(p) || ts.isPropertyDeclaration(p) || ts.isBinaryExpression(p)) || n.name) d = n;
    }
    if (d) {
      const first = lineCol(sf, d.getStart(sf))[0], last = lineCol(sf, d.end)[0];
      const named = d.kind === K.Constructor ? d : nameNode(d);
      chain.push([lineCol(sf, named.getStart(sf))[0], first, last, d.kind === K.Constructor ? "constructor" : named.getText?.(sf).slice(0, 80) ?? ""]);
    }
  }
  return chain;
}

function visitFile(checker, sf) {
  const sites = [], bases = [], implement = [], imports = [];
  const at = (n) => lineCol(sf, n.getStart(sf));
  function record(node, kind) {
    const got = answer(checker, node);
    const [line, col] = at(node);
    let whole = node;
    while (kind !== "reference" && ts.isPropertyAccessExpression(whole.parent) && whole.parent.name === whole) whole = whole.parent;
    sites.push({ line, col, start: at(whole)[0], name: node.text, kind, ...got, callers: kind === "reference" ? undefined : callers(sf, node) });
  }
  function calleeName(e) {
    e = strip(e);
    if (ts.isIdentifier(e)) return e;
    if (ts.isPropertyAccessExpression(e)) return e.name;
    return null;
  }
  const called = new Map();
  (function walk(n) {
    if (ts.isCallExpression(n) || ts.isNewExpression(n) || ts.isTaggedTemplateExpression(n)) {
      const name = calleeName(ts.isTaggedTemplateExpression(n) ? n.tag : n.expression);
      if (name && n.expression?.kind !== K.ImportKeyword) called.set(name, ts.isNewExpression(n) ? "new" : "call");
    } else if (ts.isDecorator(n) && !ts.isCallExpression(n.expression)) {
      const name = calleeName(n.expression);
      if (name) called.set(name, "decorator");
    }
    ts.forEachChild(n, walk);
  })(sf);
  (function walk(n) {
    if ((ts.isIdentifier(n) || ts.isPrivateIdentifier(n)) && n.text) {
      const p = n.parent;
      const own = p.name === n && !ts.isPropertyAccessExpression(p) && !ts.isShorthandPropertyAssignment(p) && !ts.isMetaProperty(p);
      const label = (ts.isLabeledStatement(p) || ts.isBreakOrContinueStatement(p)) && p.label === n;
      const pattern = (ts.isBindingElement(p) || ts.isImportSpecifier(p) || ts.isExportSpecifier(p)) && p.propertyName === n;
      const tag = (ts.isJsxOpeningLikeElement(p) || ts.isJsxClosingElement(p)) && /^[a-z]/.test(n.text);
      const module = ts.isImportSpecifier(p) || ts.isExportSpecifier(p) || ts.isImportClause(p) || ts.isNamespaceImport(p);
      if (module && !(ts.isImportSpecifier(p) || ts.isExportSpecifier(p)) || module && (p.propertyName ?? p.name) === n) {
        if (!ts.isNamespaceImport(p)) imports.push({ line: at(n)[0], col: at(n)[1], name: n.text, ...answer(checker, n) });
      } else if (called.has(n)) record(n, called.get(n));
      else if (!own && !label && !pattern && !module && !tag && !ts.isQualifiedName(p) || ts.isQualifiedName(p) && p.right === n) record(n, "reference");
    }
    if (ts.isClassLike(n) || ts.isInterfaceDeclaration(n)) {
      const owner = n.name ? [...at(n.name), n.name.text] : [...at(n), ""];
      for (const clause of n.heritageClauses ?? []) for (const type of clause.types) {
        const name = calleeName(type.expression);
        if (name) bases.push({ owner, name: name.text, line: at(name)[0], kind: clause.token === K.ImplementsKeyword ? "implements" : "extends", ...answer(checker, name) });
      }
      for (const m of n.members) {
        if (!m.name || ts.isConstructorDeclaration(m) || !ts.isIdentifier(m.name)) continue;
        const targets = [], seen = new Set();
        (function up(c) {
          for (const clause of c.heritageClauses ?? []) for (const type of clause.types) {
            const base = checker.getTypeAtLocation(type);
            for (const d of checker.getPropertyOfType(base, m.name.text)?.declarations ?? []) {
              const t = target(d); if (t && !seen.has(String(t))) { seen.add(String(t)); targets.push(t); }
            }
          }
        })(n);
        const isStatic = ts.canHaveModifiers(m) && ts.getModifiers(m)?.some((x) => x.kind === K.StaticKeyword);
        if (targets.length && !isStatic && ["method", "function"].includes(kindOf(m))) implement.push({ line: at(m.name)[0], col: at(m.name)[1], name: m.name.text, targets });
      }
    }
    ts.forEachChild(n, walk);
  })(sf);
  // A file can be in several projects (sources, tests, benchmarks), and not each has all its types. The one that knows most counts.
  const calls = sites.filter((s) => s.kind !== "reference"), unknown = calls.filter((s) => s.status === "unknown").length;
  if (unknown <= 0.05 * calls.length) left.delete(sf.fileName);
  const before = result.files[rel(sf.fileName)];
  if (!before || unknown < before.unknown) result.files[rel(sf.fileName)] = { sites, bases, overrides: implement, imports, unknown, errors: sf.parseDiagnostics?.length ?? 0 };
}

function run(files, options) {
  const program = ts.createProgram(files, options);
  const checker = program.getTypeChecker();
  for (const sf of program.getSourceFiles()) {
    if (!left.has(sf.fileName)) continue;
    try { visitFile(checker, sf); } catch (e) { left.delete(sf.fileName); (result.failed ??= []).push([rel(sf.fileName), String(e).slice(0, 200)]); }
  }
}
for (const config of configs) {
  if (!left.size) break;
  const read = ts.getParsedCommandLineOfConfigFile(config, extra, { ...ts.sys, onUnRecoverableConfigFileDiagnostic() {} });
  const mine = read?.fileNames.filter((f) => left.has(f)) ?? [];
  if (!mine.length) continue;
  const { noEmitOnError, declaration, emitDeclarationOnly, tsBuildInfoFile, isolatedDeclarations, ...options } = read.options;
  if (options.moduleResolution === 1 && !options.module) options.moduleResolution = ts.ModuleResolutionKind.Node10;
  run(read.fileNames, options);
}
if (left.size) run([...left], plain);
result.not_read = [...left].map(rel).filter((f) => !result.files[f]);
fs.writeFileSync(out, JSON.stringify(result));
const all = Object.values(result.files).flatMap((f) => f.sites);
const count = (f) => all.filter(f).length;
console.log(rel(repo) || path.basename(repo), "files", Object.keys(result.files).length, "calls", count((s) => s.kind !== "reference"),
  "internal", count((s) => s.kind !== "reference" && s.status === "internal"), "unknown", count((s) => s.kind !== "reference" && s.status === "unknown"),
  "references", count((s) => s.kind === "reference"), "failed", result.failed?.length ?? 0, result.failed?.[0] ?? "");
