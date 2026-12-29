import { readFileSync } from "node:fs";
import { defineConfig } from "vite";
export default defineConfig({
  plugins: [
    {
      name: "marked-license",
      generateBundle(_, bundle) {
        const entry = bundle["app.js"];
        if (entry?.type === "chunk")
          entry.code =
            "/*!\n" +
            readFileSync("node_modules/marked/LICENSE", "utf8") +
            "\n*/\n" +
            entry.code;
      },
    },
  ],
  build: {
    rolldownOptions: {
      output: { entryFileNames: "app.js", assetFileNames: "app[extname]" },
    },
  },
});
