import { spawnSync } from "node:child_process";
import os from "node:os";
import path from "node:path";

const [cmd, ...args] = process.argv.slice(2);
if (!cmd) {
  console.error("Usage: node scripts/run-cargo.mjs <command> [...args]");
  process.exit(1);
}

const targetDir =
  process.env.CARGO_TARGET_DIR ||
  path.join(os.homedir(), ".cargo-target", "ai-quota-widget");

const result = spawnSync(cmd, args, {
  stdio: "inherit",
  shell: process.platform === "win32",
  env: { ...process.env, CARGO_TARGET_DIR: targetDir },
});

process.exit(result.status ?? 1);
