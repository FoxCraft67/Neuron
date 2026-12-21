import assert from "node:assert/strict";
import test from "node:test";
import { extractImagePaths } from "./imagePaths.ts";

test("extractImagePaths preserves Unix root on file:/// and decodes Windows paths with spaces", () => {
  const text = [
    "Linux screen: ![cap](file:///home/kevin/shots/my%20cap.png)",
    "Windows URI: ![win](file:///C:/Users/kevin/Temp/screen%201.png)",
    'Windows unencoded: ![raw](C:\\Users\\kevin\\My Captures\\shot 2.webp "preview")',
    "Code span: `C:\\Users\\kevin\\.gemini\\antigravity-cli\\brain\\abc\\out.jpg`",
    "Ignore remote: ![web](https://example.com/a.png)",
  ].join("\n");

  assert.deepEqual(extractImagePaths(text), [
    "/home/kevin/shots/my cap.png",
    "C:/Users/kevin/Temp/screen 1.png",
    "C:\\Users\\kevin\\My Captures\\shot 2.webp",
    "C:\\Users\\kevin\\.gemini\\antigravity-cli\\brain\\abc\\out.jpg",
  ]);
});
