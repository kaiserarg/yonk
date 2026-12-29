import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    projects: [
      { test: { name: "runtime", include: ["src/**/*.test.ts"] } },
      {
        test: {
          name: "types",
          include: [],
          typecheck: { enabled: true, include: ["src/**/*.test-d.ts"] },
        },
      },
      { test: { name: "prop", include: ["src/**/*.test-prop.ts"] } },
    ],
  },
});
