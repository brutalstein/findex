// Which file each import of a TypeScript or JavaScript project leads to, as the TypeScript compiler resolves it.
// Workspace packages are linked into node_modules first, as a package manager would; nothing is installed or run.
// Usage: node arch_oracle.mjs <folder with node_modules/typescript> <project> <out.json>
import { createRequire } from 'node:module'
import fs from 'node:fs'
import path from 'node:path'

const [tools, given, out] = process.argv.slice(2)
const ts = createRequire(path.resolve(tools) + '/')('typescript')
const root = fs.realpathSync(given)
const files = []
const manifests = []
const walk = dir => {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name)
    if (entry.isDirectory()) { if (entry.name !== 'node_modules' && entry.name !== '.git') walk(full) }
    else if (entry.name === 'package.json') manifests.push(full)
    else if (/\.(ts|tsx|mts|cts|js|jsx|mjs|cjs)$/.test(entry.name)) files.push(full)
  }
}
walk(root)
for (const file of manifests) {
  let name
  try { name = JSON.parse(fs.readFileSync(file, 'utf8')).name } catch { continue }
  if (!name || !/^(@[\w.-]+\/)?[\w.-]+$/.test(name) || path.dirname(file) === root) continue
  const link = path.join(root, 'node_modules', name)
  if (fs.existsSync(link)) continue
  fs.mkdirSync(path.dirname(link), { recursive: true })
  fs.symlinkSync(path.dirname(file), link)
}
const configs = new Map()
const options = dir => {
  const file = ts.findConfigFile(dir, ts.sys.fileExists)
  if (!file || !file.startsWith(root)) return { allowJs: true, moduleResolution: ts.ModuleResolutionKind.Bundler }
  if (!configs.has(file)) {
    const read = ts.readConfigFile(file, ts.sys.readFile)
    let got = ts.parseJsonConfigFileContent(read.config ?? {}, { ...ts.sys, readDirectory: () => [] }, path.dirname(file)).options
    // A config that only lists others says nothing on paths: read the first that does.
    if (!got.paths && read.config?.references) for (const r of read.config.references) {
      const other = path.resolve(path.dirname(file), r.path)
      const config = other.endsWith('.json') ? other : path.join(other, 'tsconfig.json')
      if (!fs.existsSync(config) || path.dirname(config) !== path.dirname(file)) continue
      const next = ts.parseJsonConfigFileContent(ts.readConfigFile(config, ts.sys.readFile).config ?? {}, { ...ts.sys, readDirectory: () => [] }, path.dirname(config)).options
      if (next.paths) { got = next; break }
    }
    got.allowJs = true
    if (!got.moduleResolution || got.moduleResolution === ts.ModuleResolutionKind.Classic) got.moduleResolution = ts.ModuleResolutionKind.Bundler
    configs.set(file, got)
  }
  return configs.get(file)
}
const edges = []
for (const file of files) {
  const text = fs.readFileSync(file, 'utf8')
  if (text.length > 500000) continue
  const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true)
  const found = []
  // A list instead of recursion: one held-out project has a call chain too long for the stack.
  const open = [source]
  while (open.length) {
    const node = open.pop()
    let name
    if ((ts.isImportDeclaration(node) || ts.isExportDeclaration(node)) && node.moduleSpecifier) name = node.moduleSpecifier
    else if (ts.isImportEqualsDeclaration(node) && ts.isExternalModuleReference(node.moduleReference)) name = node.moduleReference.expression
    else if (ts.isCallExpression(node) && node.arguments.length && (node.expression.kind === ts.SyntaxKind.ImportKeyword || (ts.isIdentifier(node.expression) && node.expression.text === 'require'))) name = node.arguments[0]
    else if (ts.isImportTypeNode(node) && ts.isLiteralTypeNode(node.argument)) name = node.argument.literal
    if (name && ts.isStringLiteralLike(name)) found.push([name.text, source.getLineAndCharacterOfPosition(node.getStart()).line + 1])
    ts.forEachChild(node, child => { open.push(child) })
  }
  for (const [name, line] of found) {
    const answer = ts.resolveModuleName(name, file, options(path.dirname(file)), ts.sys).resolvedModule
    let to = null
    if (answer) {
      const real = fs.realpathSync(answer.resolvedFileName)
      to = real.startsWith(root + '/') && !real.includes('/node_modules/') ? path.relative(root, real) : false
    }
    edges.push([path.relative(root, file), to, line, name])
  }
}
fs.writeFileSync(out, JSON.stringify(edges))
