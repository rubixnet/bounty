import { fileURLToPath } from "node:url";
import { tag } from "./scripts/release.mjs";

export default {
  output: "standalone",
  outputFileTracingRoot: fileURLToPath(new URL("../../", import.meta.url)),
  transpilePackages: ["@traction/ui"],
  poweredByHeader: false,
  env: { TRACTION_RELEASE_TAG: tag },
};
