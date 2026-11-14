const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");

const grammarPath = path.join(__dirname, "..", "syntaxes", "foster.tmLanguage.json");
const grammar = JSON.parse(fs.readFileSync(grammarPath, "utf8"));
const literals = grammar.repository.strings.patterns;
const codePoint = new RegExp(`^(?:${literals[0].match})$`);
const ordinaryString = literals.find((item) => item.name === "string.quoted.double.foster");
const stringEscape = new RegExp(`^(?:${ordinaryString.patterns[0].match})$`);
const tripleString = literals.find((item) => item.name === "string.quoted.triple.foster");
assert.equal(tripleString.begin, '"""');
assert.equal(tripleString.end, '"""');
assert.ok(literals.indexOf(tripleString) < literals.indexOf(ordinaryString));
const expressionSubstitution = tripleString.patterns.find((item) => item.name === "meta.interpolation.foster");
assert.match("%{escape(text)}%", new RegExp(expressionSubstitution.begin));
assert.match("%{escape(text)}%", new RegExp(expressionSubstitution.end));
assert.ok(expressionSubstitution.patterns.some((item) => item.include === "#interpolation-braces"));
const operators = grammar.repository.operators.patterns;
const controlKeyword = grammar.repository.keywords.patterns.find(
  (keyword) => keyword.name === "keyword.control.foster",
);
assert.match("else", new RegExp(`^(?:${controlKeyword.match})$`));
const logicalOperator = operators.find(
  (operator) => operator.name === "keyword.operator.logical.foster",
);
const logicalKeyword = grammar.repository.keywords.patterns.find(
  (keyword) => keyword.name === "keyword.operator.logical.foster",
);

for (const literal of [String.raw`'\\'`, String.raw`'\"'`, String.raw`'\''`, String.raw`'\n'`, `'x'`]) {
  assert.match(literal, codePoint, `code-point grammar must recognize ${literal}`);
}

for (const escape of [String.raw`\\`, String.raw`\"`, String.raw`\n`, String.raw`\r`, String.raw`\t`]) {
  assert.match(escape, stringEscape, `string grammar must recognize ${escape}`);
}

for (const unsupported of [String.raw`\b`, String.raw`\/`, String.raw`\u1234`]) {
  assert.doesNotMatch(
    unsupported,
    stringEscape,
    `grammar must not advertise unsupported Foster escape ${unsupported}`,
  );
}

assert.equal(operators.some((operator) => operator.name === "keyword.operator.type.union.foster"), true);
assert.equal(
  operators.some((operator) => operator.name === "keyword.operator.qualification.foster"),
  true,
);
assert.ok(logicalOperator, "grammar must define symbolic logical operators");
assert.ok(logicalKeyword, "grammar must define the named logical operator");
for (const operator of ["!", "&&", "||"]) {
  assert.match(operator, new RegExp(`^(?:${logicalOperator.match})$`));
}
assert.match("not", new RegExp(`^(?:${logicalKeyword.match})$`));

const declarationKeyword = grammar.repository.keywords.patterns.find(
  (item) => item.name === "keyword.declaration.foster",
);
assert.match("implements", new RegExp(`^(?:${declarationKeyword.match})$`));

assert.match("use", new RegExp(`^(?:${declarationKeyword.match})$`));

const storageRegion = operators.find((item) => item.name === "variable.other.storage-region.foster");
for (const region of ["$items", "$captures"]) {
  assert.match(region, new RegExp(`^(?:${storageRegion.match})$`));
}
for (const field of ["items", "captures", ".items", ".captures"]) {
  assert.doesNotMatch(field, new RegExp(storageRegion.match));
}
