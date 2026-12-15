// Not under `it/`: Jest's testMatch doesn't pick it up.
const { sum } = require("./sum");

test("sum", () => expect(sum(1, 2)).toBe(3));
