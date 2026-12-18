import js from "@eslint/js";
import prettier from "eslint-config-prettier";
import reactHooks from "eslint-plugin-react-hooks";
import reactRefresh from "eslint-plugin-react-refresh";
import globals from "globals";
import tseslint from "typescript-eslint";

export default tseslint.config(
  {
    ignores: [
      "**/node_modules/",
      "**/.vite/",
      "**/dist/",
      "**/dist-electron/",
      "**/out/",
      "**/release/",
      "packages/protocol/src/generated/",
      "packages/app/src/generated/",
      "packages/mobile/ios/",
      "packages/mobile/android/",
      // Cargo's output, which holds the GPUI client's web build (wasm-bindgen's JavaScript).
      "gpui/target/",
      "gpui/targets/",
    ],
  },
  js.configs.recommended,
  ...tseslint.configs.strictTypeChecked,
  ...tseslint.configs.stylisticTypeChecked,
  {
    languageOptions: {
      parserOptions: {
        projectService: true,
        tsconfigRootDir: import.meta.dirname,
      },
    },
    rules: {
      "@typescript-eslint/consistent-type-imports": ["error", { fixStyle: "inline-type-imports" }],
      "@typescript-eslint/no-unused-vars": ["error", { argsIgnorePattern: "^_" }],
    },
  },
  {
    files: ["packages/app/**/*.{ts,tsx}"],
    languageOptions: { globals: globals.browser },
    plugins: { "react-hooks": reactHooks, "react-refresh": reactRefresh },
    rules: {
      ...reactHooks.configs.recommended.rules,
      "react-refresh/only-export-components": ["warn", { allowConstantExport: true }],
    },
  },
  {
    // The pages the GPUI client hands to a browser: its CEF helper's (`gpui/browser`) and the
    // shell embeds and plugin views load in (`gpui/embed_shell`).
    files: ["gpui/browser/src/**/*.js", "gpui/embed_shell/src/**/*.js"],
    languageOptions: { globals: globals.browser },
  },
  {
    // The GPUI client's web page, and the driver that runs functions inside it.
    files: ["gpui/web/**/*.{js,mjs}"],
    languageOptions: { globals: { ...globals.browser, WebAssembly: "readonly" } },
  },
  {
    files: ["gpui/worker/**/*.js"],
    languageOptions: { globals: globals.worker },
  },
  {
    files: ["packages/protocol/**/*.ts"],
    languageOptions: { globals: { ...globals.browser, ...globals.node } },
  },
  {
    files: [
      "packages/desktop/**/*.ts",
      "packages/mobile/**/*.ts",
      "**/*.config.{js,ts}",
      "packages/protocol/scripts/**/*.ts",
    ],
    languageOptions: { globals: globals.node },
  },
  {
    files: ["**/*.js", "**/*.mjs", "**/*.config.ts"],
    ...tseslint.configs.disableTypeChecked,
  },
  {
    // Node build scripts, not part of any tsconfig, so they are not type-checked above.
    files: ["**/*.mjs"],
    languageOptions: { globals: globals.node },
  },
  prettier,
);
