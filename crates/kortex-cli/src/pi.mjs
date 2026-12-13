// Kortex native Pi adapter. No npm install, shell interpolation or HTTP server.
import { spawn } from "node:child_process";
import { createInterface } from "node:readline";

function call(name, args, cwd, signal) {
  return new Promise((resolve, reject) => {
    signal?.throwIfAborted();
    const child = spawn(binary, ["--repo", cwd, "mcp"], {
      cwd,
      signal,
      stdio: ["pipe", "pipe", "ignore"],
    });
    const timer = setTimeout(
      () => finish(new Error("Kortex timed out")),
      65000,
    );
    let done = false;
    function finish(error, result) {
      if (done) return;
      done = true;
      clearTimeout(timer);
      child.stdin.end();
      child.kill();
      if (error) reject(error);
      else resolve(result);
    }
    child.on("error", finish);
    child.stdin.on("error", finish);
    child.on("close", (code) => finish(new Error(`Kortex stopped (${code})`)));
    const send = (id, method, params) =>
      child.stdin.write(
        JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n",
      );
    createInterface({ input: child.stdout }).on("line", (line) => {
      try {
        const { id, result, error } = JSON.parse(line);
        if (error) throw new Error(error.message);
        if (id === 1) {
          send(undefined, "notifications/initialized", {});
          send(2, "tools/call", { name, arguments: args });
        } else if (id === 2) {
          if (result.isError)
            throw new Error(result.content.map((c) => c.text).join("\n"));
          finish(null, {
            content: result.content,
            details: result.structuredContent,
          });
        }
      } catch (e) {
        finish(e);
      }
    });
    send(1, "initialize", {
      protocolVersion: "2025-06-18",
      capabilities: {},
      clientInfo: { name: "kortex-pi", version: "1" },
    });
  });
}

export default function kortex(pi) {
  for (const tool of catalog)
    pi.registerTool({
      ...tool,
      label: tool.name.replace("kortex_", "Kortex: "),
      execute: (_id, args, signal, _update, ctx) =>
        call(tool.name, args, ctx.cwd, signal),
    });
  pi.registerCommand("kortex", {
    description: "Inspect Kortex freshness in this project",
    handler: async (_, ctx) => {
      const r = await call("kortex_status", {}, ctx.cwd);
      ctx.ui.notify(r.content.map((c) => c.text).join("\n"), "info");
    },
  });
}
