const { sum } = require("../src/sum");

test("sum integrates", () => expect(sum(2, 2)).toBe(4));
