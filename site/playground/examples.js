// Examples shown in the playground's menu. Most are copies of cases in
// tests/fixtures/; site/playground/test/compare.mjs checks that each one merges
// in the browser exactly as `yonk merge` merges it.
export const EXAMPLES = [
  {
    "id": "ts_adjacent_additions",
    "title": "TypeScript: both sides add a function at the end",
    "path": "a.ts",
    "base": "export function add(a: number, b: number): number {\n  return a + b;\n}\n\nexport function sub(a: number, b: number): number {\n  return a - b;\n}\n",
    "ours": "export function add(a: number, b: number): number {\n  return a + b;\n}\n\nexport function sub(a: number, b: number): number {\n  return a - b;\n}\n\nexport function mul(a: number, b: number): number {\n  return a * b;\n}\n",
    "theirs": "export function add(a: number, b: number): number {\n  return a + b;\n}\n\nexport function sub(a: number, b: number): number {\n  return a - b;\n}\n\nexport function div(a: number, b: number): number {\n  return a / b;\n}\n"
  },
  {
    "id": "py_class_methods",
    "title": "Python: both sides add a method to one class",
    "path": "a.py",
    "base": "class Counter:\n    def __init__(self):\n        self.count = 0\n\n    def inc(self):\n        self.count += 1\n",
    "ours": "class Counter:\n    def __init__(self):\n        self.count = 0\n\n    def inc(self):\n        self.count += 1\n\n    def dec(self):\n        self.count -= 1\n",
    "theirs": "class Counter:\n    def __init__(self):\n        self.count = 0\n\n    def inc(self):\n        self.count += 1\n\n    def reset(self):\n        self.count = 0\n"
  },
  {
    "id": "go_struct_methods",
    "title": "Go: methods added on both sides",
    "path": "a.go",
    "base": "package calc\n\ntype Counter struct {\n\tn int\n}\n\nfunc (c *Counter) Inc() {\n\tc.n++\n}\n",
    "ours": "package calc\n\ntype Counter struct {\n\tn int\n}\n\nfunc (c *Counter) Inc() {\n\tc.n++\n}\n\nfunc (c *Counter) Dec() {\n\tc.n--\n}\n",
    "theirs": "package calc\n\ntype Counter struct {\n\tn int\n}\n\nfunc (c *Counter) Inc() {\n\tc.n++\n}\n\nfunc (c *Counter) Reset() {\n\tc.n = 0\n}\n"
  },
  {
    "id": "rust_impl_methods",
    "title": "Rust: both sides add a method to one impl",
    "path": "a.rs",
    "base": "struct Queue {\n    items: Vec<u32>,\n}\n\nimpl Queue {\n    fn push(&mut self, item: u32) {\n        self.items.push(item);\n    }\n}\n",
    "ours": "struct Queue {\n    items: Vec<u32>,\n}\n\nimpl Queue {\n    fn push(&mut self, item: u32) {\n        self.items.push(item);\n    }\n\n    fn len(&self) -> usize {\n        self.items.len()\n    }\n}\n",
    "theirs": "struct Queue {\n    items: Vec<u32>,\n}\n\nimpl Queue {\n    fn push(&mut self, item: u32) {\n        self.items.push(item);\n    }\n\n    fn clear(&mut self) {\n        self.items.clear();\n    }\n}\n"
  },
  {
    "id": "js_import_additions",
    "title": "JavaScript: both sides add an import",
    "path": "a.js",
    "base": "import { a } from \"./a\";\nimport { b } from \"./b\";\n\n\nexport function add(a, b) {\n  return a + b;\n}\n\nexport function sub(a, b) {\n  return a - b;\n}\n",
    "ours": "import { a } from \"./a\";\nimport { b } from \"./b\";\nimport { c } from \"./c\";\n\n\nexport function add(a, b) {\n  return a + b;\n}\n\nexport function sub(a, b) {\n  return a - b;\n}\n",
    "theirs": "import { a } from \"./a\";\nimport { b } from \"./b\";\nimport { d } from \"./d\";\n\n\nexport function add(a, b) {\n  return a + b;\n}\n\nexport function sub(a, b) {\n  return a - b;\n}\n"
  },
  {
    "id": "package_json_deps",
    "title": "package.json: both sides add a dependency",
    "path": "package.json",
    "base": "{\n  \"name\": \"shop\",\n  \"version\": \"1.4.0\",\n  \"dependencies\": {\n    \"express\": \"^4.21.0\",\n    \"zod\": \"^3.24.0\"\n  }\n}\n",
    "ours": "{\n  \"name\": \"shop\",\n  \"version\": \"1.4.0\",\n  \"dependencies\": {\n    \"express\": \"^4.21.0\",\n    \"nanoid\": \"^5.0.0\",\n    \"zod\": \"^3.24.0\"\n  }\n}\n",
    "theirs": "{\n  \"name\": \"shop\",\n  \"version\": \"1.4.0\",\n  \"dependencies\": {\n    \"express\": \"^4.21.0\",\n    \"pino\": \"^9.5.0\",\n    \"zod\": \"^3.24.0\"\n  }\n}\n"
  },
  {
    "id": "changelog",
    "title": "CHANGELOG.md: both sides add an entry",
    "path": "CHANGELOG.md",
    "base": "# Changelog\n\n## Unreleased\n\n- Faster startup\n",
    "ours": "# Changelog\n\n## Unreleased\n\n- Faster startup\n- Add discount codes\n",
    "theirs": "# Changelog\n\n## Unreleased\n\n- Faster startup\n- Fix rounding of totals\n"
  },
  {
    "id": "ts_same_function_disjoint_edits",
    "title": "TypeScript: both sides edit one function",
    "path": "a.ts",
    "base": "export function total(items: number[]): number {\n  let sum = 0;\n  for (const x of items) {\n    sum += x;\n  }\n  const count = items.length;\n  console.log(\"items\", count);\n  return sum;\n}\n",
    "ours": "export function total(items: number[]): number {\n  let sum = 0; // running total\n  for (const x of items) {\n    sum += x;\n  }\n  const count = items.length;\n  console.log(\"items\", count);\n  return sum;\n}\n",
    "theirs": "export function total(items: number[]): number {\n  let sum = 0;\n  for (const x of items) {\n    sum += x;\n  }\n  const count = items.length;\n  console.debug(\"items\", count);\n  return sum;\n}\n"
  },
  {
    "id": "py_broken_reference",
    "title": "Python: a rename and a new call that Git merges into broken code",
    "path": "a.py",
    "base": "def load_user(id):\n    return db.get(id)\n\n\ndef main():\n    return 0\n",
    "ours": "def fetch_user(id):\n    return db.get(id)\n\n\ndef main():\n    return 0\n",
    "theirs": "def load_user(id):\n    return db.get(id)\n\n\ndef main():\n    user = load_user(1)\n    return user.id\n"
  },
  {
    "id": "py_same_line_conflict",
    "title": "Python: a real conflict, two edits to one line",
    "path": "a.py",
    "base": "def add(a, b):\n    return a + b\n\n\ndef sub(a, b):\n    return a - b\n",
    "ours": "def add(a, b):\n    return a + b + 1\n\n\ndef sub(a, b):\n    return a - b\n",
    "theirs": "def add(a, b):\n    return a + b + 2\n\n\ndef sub(a, b):\n    return a - b\n"
  }
];
