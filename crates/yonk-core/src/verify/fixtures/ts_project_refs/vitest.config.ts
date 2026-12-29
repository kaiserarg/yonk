import { defineConfig } from "vitest/config";

// Projects defined in config files with non-standard names.
export default defineConfig({
  test: {
    projects: ["./packages/app/vitest.unit.config.ts", "packages/app/vitest.types.config.mts"],
  },
});
