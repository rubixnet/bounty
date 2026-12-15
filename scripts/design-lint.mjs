// Run from the repository root. Never load or execute a project's config or scripts.
import { readdirSync, readFileSync } from "node:fs";
import postcss from "postcss";
import ts from "typescript";

const rules = {
  hackclub: "import Hack Club packages through @traction/ui",
  icon: "use the icon component from @traction/ui",
  color: "use a design token instead of a literal color",
  spacing: "use the shared spacing scale",
};
const issues = new Set();
let checked = 0;

// Libraries whose package names don't contain a separate "icons" segment.
const iconPackages = new Set([
  "react-feather", "heroicons", "phosphor-react", "font-awesome", "fontawesome", "mdi",
  "@primer/octicons", "@primer/octicons-react", "remixicon", "ionicons", "react-ionicons",
  "boxicons",
]);

function isIconPackage(specifier) {
  // CDN URLs may include an npm version and a path within the package.
  const path = specifier.replace(/^(?:https?:)?\/\/[^/]+\/(?:npm\/|ajax\/libs\/)?/i, "");
  const name = path.toLowerCase().match(/^(?:@[^/]+\/)?[^/@?#]+/)?.[0];
  // Check just the package. Unrelated packages can also have an /icons subpath.
  return iconPackages.has(name) || /(?:^|[@/-])icons(?:$|[-/])/.test(name) ||
    /^(?:lucide|iconoir)(?:-|$)|^@(?:lucide|iconoir|heroicons|fortawesome|iconify|iconify-json|mdi|remixicon)\//.test(name);
}

const hexColor = /#(?:[\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})(?![a-z\d-])/i;
const colorFunction = /\b(?:rgba?|hsla?|hwb|(?:ok)?l(?:ab|ch))\(\s*[\d.]/i;
const utility = /\b(?:[mp][xytrblse]?|gap(?:-[xy])?|space-[xy]|inset(?:-[xy])?|top|right|bottom|left|start|end|(?:min-|max-)?[wh]|size|basis|translate-[xy]|border-spacing(?:-[xy])?)-\[([^\]]+)\]/gi;
// Normalize CSS and React property names (padding-inline-start / paddingInlineStart).
const spacing = /^(?:(?:scroll)?(?:padding|margin|inset)(?:inline|block)?(?:start|end|top|right|bottom|left)?|(?:grid)?(?:row|column)?gap|borderSpacing|top|right|bottom|left)$/i;
const scale = /^(?:spacing|--(?:[\w-]+-)?(?:spacing|space)(?:-[\w*-]+)?)$/i;
// Absolute, font-relative, viewport and container lengths, plus percentages.
const length = /(?<![\w.-])-?(\d*\.?\d+(?:e[+-]?\d+)?)(?:px|pt|pc|cm|mm|q|in|r?(?:em|ex|cap|ch|ic|lh)|(?:[sld]?v|cq)(?:[whib]|min|max)|%)(?!\w)/gi;

function customSpacing(value) {
  // CSS shorthand can mix zero, auto, token references and literal lengths.
  const number = value.trim().match(/^([+-]?(?:\d*\.)?\d+(?:e[+-]?\d+)?)$/i);
  if (number) return Number(number[1]) !== 0;
  return [...value.matchAll(length)].some(([, n]) => Number(n) !== 0);
}

// Only follow expressions that can supply the value. Conditions, token indices
// and arguments to token helpers can contain unrelated numbers.
function* results(node) {
  if (ts.isParenthesizedExpression(node) || ts.isAssertionExpression(node) ||
      ts.isSatisfiesExpression(node) || ts.isNonNullExpression(node)) {
    yield* results(node.expression);
  } else if (ts.isConditionalExpression(node)) {
    yield* results(node.whenTrue);
    yield* results(node.whenFalse);
  } else if (ts.isBinaryExpression(node) && (
    node.operatorToken.kind === ts.SyntaxKind.QuestionQuestionToken ||
    node.operatorToken.kind === ts.SyntaxKind.BarBarToken
  )) {
    yield* results(node.left);
    yield* results(node.right);
  } else if (ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.AmpersandAmpersandToken) {
    yield* results(node.right);
  } else {
    yield node;
  }
}

function property(name, value, report) {
  if (scale.test(name) || (spacing.test(name.replaceAll("-", "")) && customSpacing(value))) {
    report("spacing");
  }
}

function designText(text, report) {
  // Fragment references (e.g. SVG gradients) aren't color declarations.
  const paints = text.replace(/url\(\s*['"]?#[\w-]+['"]?\s*\)/gi, "");
  if (hexColor.test(paints) || colorFunction.test(paints)) report("color");
  for (const [, value] of text.matchAll(utility)) {
    if (customSpacing(value.replaceAll("_", " "))) report("spacing");
  }
  // Inline styles, CSS templates and Tailwind arbitrary properties.
  for (const [, key, value] of text.matchAll(/(?:^|[;{"'\[])\s*([\w-]+)\s*:\s*([^;{}"<>'[\]]+)/g)) {
    property(key, value.replaceAll("_", " "), report);
  }
}

function dependency(specifier, report) {
  specifier = specifier.split("/node_modules/").at(-1);
  if (/(?:^|\/)@hackclub\//i.test(specifier)) report("hackclub");
  else if (isIconPackage(specifier)) report("icon");
}

const reference = /(?:@(?:import|plugin|use|reference)|\b(?:href|src)\s*=|\b(?:import|require|url)\s*\(|\b(?:from|import)\s+(?=['"]))\s*(?:url\(\s*)?['"]?([^'"\s)]+)/gi;

function markup(text, report) {
  const source = text.replace(/<!--[\s\S]*?-->|\/\*[\s\S]*?\*\//g, "");
  for (const [, specifier] of source.matchAll(reference)) {
    dependency(specifier, report);
  }
  designText(source.replace(/\bhref\s*=\s*["']#[\w-]+["']/gi, ""), report);
}

const stylesheetPath = /\.(?:[ps]?css|sass|less)$/i;

function stylesheet(source, path, at) {
  // Indented Sass has no braces or semicolons separating declarations.
  if (/\.sass$/i.test(path)) {
    for (const [line, text] of source.split("\n").entries()) {
      if (!text.trimStart().startsWith("//")) markup(text, at(line + 1));
    }
    return;
  }
  postcss.parse(source, { from: path }).walk((node) => {
    const report = at(node.source.start.line);
    if (node.type === "decl") {
      property(node.prop, node.value, report);
      markup(node.value, report);
    } else if (node.type === "atrule") {
      markup(`@${node.name} ${node.params}`, report);
    }
  });
}

function isModuleSpecifier(node) {
  if (ts.isTemplateHead(node)) node = node.parent;
  const parent = node.parent;
  if (ts.isImportDeclaration(parent) || ts.isExportDeclaration(parent)) {
    return parent.moduleSpecifier === node;
  }
  if (ts.isCallExpression(parent)) {
    const callee = parent.expression;
    return (
      callee.kind === ts.SyntaxKind.ImportKeyword ||
      callee.text === "require" ||
      memberName(callee) === "require" ||
      (ts.isPropertyAccessExpression(callee) && callee.expression.text === "require")
    );
  }
  return ts.isExternalModuleReference(parent) ||
    (ts.isLiteralTypeNode(parent) && ts.isImportTypeNode(parent.parent));
}

const styleName = /^(?:styles?|css|sx|theme)$|Styles?$/;
const linkName = /^(?:href|xlinkHref|src|url|start_url|hash)$/;
const textAttribute = /^(?:aria-label|aria-description|alt|title|placeholder)$/;

function propertyName(name) {
  if (ts.isComputedPropertyName(name) && ts.isStringLiteralLike(name.expression)) {
    return name.expression.text;
  }
  return name.text;
}

function memberName(node) {
  if (ts.isPropertyAccessExpression(node)) return node.name.text;
  if (ts.isElementAccessExpression(node) && ts.isStringLiteralLike(node.argumentExpression)) {
    return node.argumentExpression.text;
  }
}

// A fragment can look exactly like a hex color. Limit the exemption to
// destination and selector arguments, never a whole statement or JSX tag.
function linkValue(node) {
  if (ts.isJsxAttribute(node) && linkName.test(node.name.text)) {
    return node.initializer?.expression ?? node.initializer;
  }
  if (ts.isPropertyAssignment(node) && linkName.test(node.name.text)) return node.initializer;
  if (ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.EqualsToken &&
      linkName.test(memberName(node.left) ?? node.left.text)) return node.right;
  if (ts.isCallExpression(node)) {
    const method = memberName(node.expression);
    const [first, second] = node.arguments;
    if (method === "setAttribute" && first && ts.isStringLiteralLike(first) && linkName.test(first.text)) {
      return second;
    }
    if (/^(?:querySelector(?:All)?|matches|closest)$/.test(method)) return first;
  }
}

// Use this file's lexical scope without loading imports or ambient declarations.
function localChecker(file) {
  const options = { allowJs: true, noLib: true, noResolve: true, types: [] };
  const host = ts.createCompilerHost(options);
  host.getSourceFile = (name) => name === file.fileName ? file : undefined;
  host.fileExists = () => false;
  host.readFile = () => undefined;
  return ts.createProgram([file.fileName], options, host).getTypeChecker();
}

function script(source, path, at) {
  const kind = /\.webmanifest$/i.test(path) ? ts.ScriptKind.JSON : undefined;
  const file = ts.createSourceFile(path, source, ts.ScriptTarget.Latest, true, kind);
  const tailwindConfig = /\/tailwind\.config\./i.test(path);
  let checker;

  function localVariable(node) {
    checker ??= localChecker(file);
    const symbol = ts.isShorthandPropertyAssignment(node.parent)
      ? checker.getShorthandAssignmentValueSymbol(node.parent)
      : checker.getSymbolAtLocation(node);
    const declaration = symbol?.valueDeclaration;
    if (declaration && ts.isVariableDeclaration(declaration)) return declaration;
  }

  function constant(node) {
    const declaration = localVariable(node);
    if (declaration && (declaration.parent.flags & ts.NodeFlags.Const)) return declaration;
  }

  function scriptProperty(name, expression, report) {
    if (scale.test(name)) return report("spacing");
    if (!expression || !spacing.test(name.replaceAll("-", ""))) return;
    const checked = new Set();
    function inspect(expression) {
      for (const value of results(expression)) {
        if (ts.isObjectLiteralExpression(value) || ts.isArrayLiteralExpression(value)) {
          report("spacing");
        } else if (ts.isPrefixUnaryExpression(value) &&
            [ts.SyntaxKind.MinusToken, ts.SyntaxKind.PlusToken].includes(value.operator)) {
          inspect(value.operand);
        } else if (ts.isNumericLiteral(value) || ts.isStringLiteralLike(value)) {
          if (customSpacing(value.text)) report("spacing");
        } else if (ts.isTemplateExpression(value)) {
          if (customSpacing(value.getText())) report("spacing");
          for (const span of value.templateSpans) inspect(span.expression);
        } else if (ts.isIdentifier(value)) {
          const initializer = constant(value)?.initializer;
          if (initializer && !checked.has(initializer)) {
            checked.add(initializer);
            inspect(initializer);
          }
        }
      }
    }
    inspect(expression);
  }

  function tailwindSpace(node, name) {
    if (!tailwindConfig || name !== "space" || !ts.isObjectLiteralExpression(node.parent)) return false;
    const container = node.parent.parent;
    if (!ts.isPropertyAssignment(container)) return false;
    const parent = propertyName(container.name);
    const outer = container.parent.parent;
    return parent === "theme" ||
      (parent === "extend" && ts.isPropertyAssignment(outer) && propertyName(outer.name) === "theme");
  }

  // A style or link prop may take a local binding declared before the JSX.
  const styleBindings = new Set();
  const links = new Set();
  const linkBindings = new Set();
  const otherUses = new Set();
  const textValues = new Set();
  const references = new Map();
  function collect(node) {
    const link = linkValue(node);
    if (link) {
      for (const value of results(link)) {
        links.add(value);
        if (ts.isIdentifier(value)) linkBindings.add(value.text);
      }
    }
    if (ts.isIdentifier(node) &&
        (node.parent.name !== node || ts.isShorthandPropertyAssignment(node.parent))) {
      if (!links.has(node)) otherUses.add(node.text);
      if (!references.has(node.text)) references.set(node.text, []);
      references.get(node.text).push(node);
    }
    if (ts.isJsxAttribute(node)) {
      const value = node.initializer?.expression ?? node.initializer;
      if (value && textAttribute.test(node.name.text)) {
        for (const result of results(value)) textValues.add(result);
      } else if (value && styleName.test(node.name.text)) {
        for (const result of results(value)) {
          if (ts.isIdentifier(result)) styleBindings.add(result.text);
        }
      }
    }
    ts.forEachChild(node, collect);
  }
  collect(file);

  // The same binding can supply a label and a style. Only exempt text-only uses.
  for (const value of [...textValues]) {
    if (!ts.isIdentifier(value)) continue;
    const declaration = constant(value);
    if (!declaration?.initializer || declaration.parent.parent.modifiers?.some(
      (modifier) => modifier.kind === ts.SyntaxKind.ExportKeyword,
    )) continue;
    const otherUse = references.get(value.text)?.some(
      (use) => !textValues.has(use) && localVariable(use) === declaration,
    );
    if (!otherUse) {
      for (const result of results(declaration.initializer)) textValues.add(result);
    }
  }

  function styleTarget(node) {
    if (ts.isIdentifier(node)) return styleName.test(node.text) || styleBindings.has(node.text);
    return styleName.test(memberName(node));
  }

  // Property names such as top and left also occur in ordinary data.
  function startsStyleContext(node) {
    if (node.type && /\bCSSProperties\b/.test(node.type.getText(file))) return true;
    if (ts.isVariableDeclaration(node)) return styleTarget(node.name);
    if (ts.isJsxAttribute(node) || ts.isPropertyAssignment(node)) return styleName.test(node.name.text);
    if (ts.isCallExpression(node)) return /^(css|createStyles)$/.test(node.expression.text);
    return false;
  }

  function visit(node, styling) {
    const report = at(file.getLineAndCharacterOfPosition(node.getStart(file)).line + 1);
    if (ts.isVariableDeclaration(node) && node.initializer && ts.isIdentifier(node.name)) {
      const name = node.name.text;
      if ((linkName.test(name) || linkBindings.has(name)) && !otherUses.has(name)) {
        for (const value of results(node.initializer)) links.add(value);
      }
    }
    if (ts.isVariableDeclaration(node) || ts.isPropertyAssignment(node)) {
      const name = propertyName(node.name);
      const value = node.initializer;
      if (tailwindSpace(node, name)) {
        report("spacing");
      } else if (styling && name && ts.isPropertyAssignment(node)) {
        scriptProperty(name, value, report);
      } else if (value && scale.test(name)) {
        for (const result of results(value)) {
          if (ts.isObjectLiteralExpression(result) || ts.isArrayLiteralExpression(result)) report("spacing");
        }
      }
    } else if (styling && ts.isShorthandPropertyAssignment(node)) {
      const name = node.name.text;
      if (tailwindSpace(node, name)) report("spacing");
      else {
        const initializer = spacing.test(name) ? localVariable(node.name)?.initializer : undefined;
        scriptProperty(name, initializer, report);
      }
    } else if (ts.isBinaryExpression(node) && node.operatorToken.kind === ts.SyntaxKind.EqualsToken) {
      const { left, right } = node;
      const key = memberName(left);
      if (key && (styling || styleTarget(left.expression))) {
        scriptProperty(key, right, report);
      }
    } else if (
      ts.isCallExpression(node) && memberName(node.expression) === "setProperty" &&
      styleTarget(node.expression.expression)
    ) {
      const [key, value] = node.arguments;
      if (value && ts.isStringLiteralLike(key)) scriptProperty(key.text, value, report);
    }
    if (ts.isStringLiteralLike(node) || ts.isTemplateLiteralToken(node)) {
      const link = links.has(node);
      if (isModuleSpecifier(node) || link || node.text.startsWith("@hackclub/")) {
        dependency(node.text, report);
      }
      // A template's static chunks inherit the context of the template itself.
      const template = ts.isTemplateHead(node) ? node.parent
        : ts.isTemplateSpan(node.parent) && node.parent.literal === node ? node.parent.parent : node;
      const text = textValues.has(template);
      if (!text && (!link || !/^[^\s<>"']*#[\w-]+$/.test(node.text))) {
        markup(node.text, report);
      }
    }
    const childStyling = styling || startsStyleContext(node);
    ts.forEachChild(node, (child) => visit(child, childStyling));
  }
  visit(file, tailwindConfig);
}

function manifest(source, path, report) {
  // Only direct dependencies keep the @hackclub/ prefix visible at import sites.
  const pkg = JSON.parse(source);
  for (const group of ["dependencies", "devDependencies", "peerDependencies", "optionalDependencies"]) {
    for (const [name, version] of Object.entries(pkg[group] ?? {})) {
      if (version.startsWith("npm:")) dependency(version.slice(4), report);
      else if (path !== "packages/ui/package.json" || !name.startsWith("@hackclub/")) {
        dependency(name, report);
      }
    }
  }
}

function scan(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    // Keep repository paths in slash form even on Windows.
    const path = `${dir}/${entry.name}`;
    if (["node_modules", ".next"].includes(entry.name) || path === "apps/web/next-env.d.ts") continue;
    if (!entry.isDirectory() && /^\.env(?:$|[._-])/i.test(entry.name)) continue;
    if (entry.isSymbolicLink()) throw new Error("Cannot lint linked source: " + path);
    if (entry.isDirectory()) {
      if (path !== "packages/ui/src/design-seam") scan(path);
      continue;
    }
    if (!stylesheetPath.test(path) && !/\.(?:[cm]?[jt]sx?|svg|html?|mdx|json|webmanifest)$/i.test(path)) continue;
    checked++;
    const source = readFileSync(path, "utf8");
    const at = (line) => (rule) => issues.add(`${path}:${line}: ${rule} - ${rules[rule]}`);
    if (entry.name === "package.json") manifest(source, path, at(1));
    else if (stylesheetPath.test(path)) stylesheet(source, path, at);
    else if (/\.(?:svg|html?|mdx)$/i.test(path)) markup(source, at(1));
    else script(source, path, at);
  }
}

scan("apps/web");
scan("packages/ui");
for (const issue of issues) console.error(issue);
console.log(`Design seam: ${checked} files, ${issues.size} violations`);
if (issues.size) process.exitCode = 1;
