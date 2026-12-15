// No `.test.` marker: Jest's `testMatch` names `checks/`.
const { sum } = require("../src/sum");

test("sum checks", () => expect(sum(0, 0)).toBe(0));
