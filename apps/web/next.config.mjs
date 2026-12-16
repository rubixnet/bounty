import { fileURLToPath } from "node:url";
import { sourceUrl, tag } from "./scripts/release.mjs";

export default {
  output: "standalone",
  outputFileTracingRoot: fileURLToPath(new URL("../../", import.meta.url)),
  transpilePackages: ["@traction/ui"],
  images: { unoptimized: true },
  poweredByHeader: false,
  env: { TRACTION_RELEASE_TAG: tag, TRACTION_SOURCE_URL: sourceUrl },
};
