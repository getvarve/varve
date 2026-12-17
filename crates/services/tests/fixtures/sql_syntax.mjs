// Writes sql_syntax.json: what CodeMirror's @codemirror/lang-sql (the Tauri query
// editor) makes of a corpus of scripts, so `varve-services`' port can be checked
// against it. Run from the repository root while packages/ui still has the package:
//   node crates/services/tests/fixtures/sql_syntax.mjs
import { writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { URL, fileURLToPath } from 'node:url';

const ui = createRequire(new URL('../../../../packages/ui/package.json', import.meta.url));
const langSqlPath = ui.resolve('@codemirror/lang-sql');
// The editor packages as lang-sql itself loads them, so that all share one copy.
const langSql = createRequire(langSqlPath);
const { MariaSQL, MySQL, PostgreSQL, sql } = await import(langSqlPath);
const { EditorState } = await import(langSql.resolve('@codemirror/state'));
const { CompletionContext } = await import(langSql.resolve('@codemirror/autocomplete'));
const { syntaxTree } = await import(langSql.resolve('@codemirror/language'));

const STYLE = {
  Keyword: 'keyword', Type: 'keyword', Builtin: 'keyword',
  String: 'string', QuotedIdentifier: 'string', Bytes: 'string',
  Number: 'number', Bits: 'number', Bool: 'number', Null: 'number',
  LineComment: 'comment', BlockComment: 'comment',
};

const common = [
  'SELECT id, name FROM customers WHERE id = 1;',
  "select * from t where a = 'it''s' and b <> 2.5e-3 or c is null and d = true",
  '-- a comment\nSELECT 1; /* block /* nested */ still */ SELECT .5, 1., 0x1F, X\'AB\', B\'0101\'',
  "INSERT INTO \"Mixed Case\" (a, b) VALUES (N'n', E'esc\\'aped')",
  'select t.select, s.from from schema1.t as s',
  "SELECT _utf8mb4'x', _id, unknown, FALSE",
  "SELECT 'unclosed",
  '/* unclosed comment\nSELECT',
  'SELECT a::int, b || c, d @> e, f ->> \'k\' FROM x',
  'SELECT café, naïve FROM t',
  'SELECT `ticked`, "double", @var, @@global.x, ? FROM t',
  'SELECT $1, $$body$$, $fn$ select 1 $fn$, $tag',
  '# hash comment\nSELECT 0b101, 1 --not a comment in mysql\n-- yes a comment',
  'CREATE TABLE t (id bigserial, j jsonb, u uuid, n tinyint unsigned, s mediumtext)',
  'SHOW TABLES; DELIMITER //; help; status',
  '',
  '   \n\t',
];

const completions = [
  ['SEL', 3], ['sel', 3], ['SELECT * FR', 11], ['SELECT ', 7], ["SELECT 'fr", 10],
  ["SELECT 'x'", 10], ['-- sel', 6], ['/* sel */', 9], ['/* sel', 6], ['SELECT t.', 9], ['SELECT t.na', 11],
  ['SELECT "fr', 10], ['SELECT `fr', 10], ['SELECT cd', 9], ['x', 1], ['zzzzqqq', 7], ['SELECT 1', 8],
];

const dialects = { postgres: PostgreSQL, mysql: MySQL, mariadb: MariaSQL };
const out = {};
for (const [name, dialect] of Object.entries(dialects)) {
  const spans = common.map((text) => {
    const result = [];
    const tree = dialect.language.parser.parse(text);
    tree.iterate({
      enter(node) {
        const style = STYLE[node.name];
        if (style) result.push([node.from, node.to - node.from, style]);
      },
    });
    return { text, spans: result };
  });
  const complete = [];
  for (const explicit of [false, true]) {
    for (const [text, pos] of completions) {
      const state = EditorState.create({ doc: text, extensions: [sql({ dialect, upperCaseKeywords: true })] });
      syntaxTree(state);
      const context = new CompletionContext(state, pos, explicit);
      let result = null;
      for (const source of state.languageDataAt('autocomplete', pos)) {
        const answer = source(context);
        if (answer) result = answer;
      }
      complete.push({ text, pos, explicit, from: result ? result.from : null });
    }
  }
  out[name] = { spans, complete };
}
writeFileSync(fileURLToPath(new URL('sql_syntax.json', import.meta.url)), `${JSON.stringify(out, null, 1)}\n`);
