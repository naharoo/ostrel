// OpenCode (V2) plugin: deterministic Rust feedback for the agent.
//   - after every edit, formats the touched .rs files and appends `cargo check` findings to the tool result
//   - asks the user before an edit changes the lint tables in a Cargo.toml
//   - when the session goes idle, runs the definition of done and sends failures back to the agent
// The checks live in .agents/hooks/rust-agent-check.sh, shared with the Claude Code hooks.

import { spawn } from "node:child_process"
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises"
import { tmpdir } from "node:os"
import { basename, isAbsolute, join, resolve } from "node:path"
import { fileURLToPath } from "node:url"

const script = fileURLToPath(new URL("../../.agents/hooks/rust-agent-check.sh", import.meta.url))
const maxGateRetries = Number(process.env.RUST_AGENT_MAX_BLOCKS ?? 3)
const editTools = /^(?:edit|multiedit|write|patch|apply_patch)$/i
const pathKeys = ["filePath", "file_path", "path", "file"]
const patchHeader = /^\*\*\* (?:Add|Update|Delete) File: (.+)$|^\*\*\* Move to: (.+)$/gm
const patchMarker = /^\*\*\* (?:Add|Update|Delete) File: /m
const lintLine = /^\s*[-+]\s*(?:\[(?:workspace\.)?lints|[a-z_]+\s*=\s*(?:\{[^}]*level|"(?:allow|warn|deny|forbid)"))/m

interface Run {
  code: number
  output: string
}

function run(args: string[], cwd: string): Promise<Run> {
  return new Promise((done) => {
    const child = spawn("bash", [script, ...args], { cwd, stdio: ["ignore", "pipe", "pipe"] })
    let output = ""
    child.stdout.on("data", (chunk: Buffer) => (output += chunk.toString()))
    child.stderr.on("data", (chunk: Buffer) => (output += chunk.toString()))
    child.on("error", (error: Error) => done({ code: 0, output: `rust-guard could not run ${script}: ${error.message}` }))
    child.on("close", (code: number | null) => done({ code: code ?? 1, output: output.trim() }))
  })
}

function stringField(input: Record<string, unknown>, ...keys: string[]): string | undefined {
  for (const key of keys) {
    const value = input[key]
    if (typeof value === "string") return value
  }
  return undefined
}

function touchedPaths(input: unknown, directory: string): string[] {
  if (typeof input !== "object" || input === null) return []
  const fields = input as Record<string, unknown>
  const paths = new Set<string>()
  const direct = stringField(fields, ...pathKeys)
  if (direct) paths.add(direct)
  for (const value of Object.values(fields)) {
    if (typeof value !== "string") continue
    for (const match of value.matchAll(patchHeader)) paths.add((match[1] ?? match[2]).trim())
  }
  return [...paths].map((path) => (isAbsolute(path) ? path : resolve(directory, path)))
}

function patchText(input: Record<string, unknown>): string | undefined {
  return Object.values(input).find((value): value is string => typeof value === "string" && patchMarker.test(value))
}

async function proposedManifest(input: Record<string, unknown>, path: string): Promise<string | undefined> {
  const content = stringField(input, "content")
  if (content !== undefined) return content
  const oldText = stringField(input, "oldString", "old_string")
  const newText = stringField(input, "newString", "new_string")
  if (oldText === undefined || newText === undefined) return undefined
  const current = await readFile(path, "utf8").catch(() => undefined)
  if (current === undefined) return undefined
  const all = input.replaceAll === true || input.replace_all === true
  return all ? current.split(oldText).join(newText) : current.replace(oldText, () => newText)
}

async function changesLints(input: Record<string, unknown>, path: string, directory: string): Promise<boolean> {
  const patch = patchText(input)
  if (patch !== undefined) return lintLine.test(patch)
  const proposed = await proposedManifest(input, path)
  if (proposed === undefined) return false
  const scratch = await mkdtemp(join(tmpdir(), "rust-guard-"))
  try {
    const candidate = join(scratch, "Cargo.toml")
    await writeFile(candidate, proposed)
    return (await run(["lints-changed", path, candidate], directory)).code !== 0
  } finally {
    await rm(scratch, { recursive: true, force: true })
  }
}

function withFeedback(result: { content?: unknown }, feedback: string): { content: unknown } {
  const content = result.content
  if (Array.isArray(content)) return { ...result, content: [...content, { type: "text", text: feedback }] }
  const text = typeof content === "string" && content.length > 0 ? `${content}\n\n${feedback}` : feedback
  return { ...result, content: text }
}

export default {
  id: "rust-guard",
  async setup(ctx: any) {
    const directory: string = ctx.location.directory
    const editedSessions = new Set<string>()
    const failedGates = new Map<string, number>()

    await ctx.tool.hook("execute.before", async (event: any) => {
      if (!editTools.test(event.tool) || typeof event.input !== "object" || event.input === null) return
      for (const path of touchedPaths(event.input, directory)) {
        if (basename(path) !== "Cargo.toml") continue
        if (!(await changesLints(event.input, path, directory))) continue
        await ctx.permission.assert({
          sessionID: event.sessionID,
          agent: event.agent,
          source: { type: "tool", messageID: event.messageID, id: event.id },
          action: "rust_lint_config",
          resources: [path],
        })
      }
    })

    await ctx.tool.hook("execute.after", async (event: any) => {
      if (event.status !== "completed" || !editTools.test(event.tool)) return
      const rust = touchedPaths(event.input, directory).filter(
        (path) => path.endsWith(".rs") || basename(path) === "Cargo.toml",
      )
      if (rust.length === 0) return
      editedSessions.add(event.sessionID)
      const check = await run(["edit", ...rust], directory)
      if (check.code !== 0 && check.output) event.result = withFeedback(event.result ?? {}, check.output)
    })

    await ctx.session.hook("experimental.idle", async (event: any) => {
      if (!editedSessions.has(event.sessionID)) return
      if (event.background.length > 0) return
      const gate = await run(["gate"], directory)
      if (gate.code === 0) {
        editedSessions.delete(event.sessionID)
        failedGates.delete(event.sessionID)
        return
      }
      const failures = (failedGates.get(event.sessionID) ?? 0) + 1
      if (failures > maxGateRetries) {
        editedSessions.delete(event.sessionID)
        failedGates.delete(event.sessionID)
        return
      }
      failedGates.set(event.sessionID, failures)
      await ctx.session.synthetic({
        sessionID: event.sessionID,
        description: "Rust gate failed",
        text: `The Rust definition of done failed (attempt ${failures} of ${maxGateRetries}). Fix it before finishing.\n\n${gate.output}`,
      })
    })
  },
}
