#!/usr/bin/env node
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const [dataDir, ...selectedIds] = process.argv.slice(2);
assert.ok(dataDir, "Pass a run-owned dev app data directory with installed Local models.");
const nano = "cohere-transcribe-2.0-nano";
const localModels = {
  "parakeet-ultra": "parakeet-ultra-coreml",
  [nano]: `${nano}-coreml`,
  "phonon-2.5": "phonon-2.5-coreml",
  "fluid-speech-pro": "fluid-speech-pro-coreml",
  "whisper-large-v3-turbo-local": "whisper-large-v3-turbo-coreml",
};
const executable = path.join(
  root,
  ".tauri-helper/Clovy Local Transcriber.app/Contents/MacOS/clovy-local-transcriber",
);
const fixture = path.join(root, "src-tauri/tests/fixtures/parakeet-pt.wav");
// Repeat the checked-in mono PCM16 speech after a fully silent window.
// The second phrase must survive decoding and be timed on the original clock.
const tailMs = 66_000;
function writeLongFixture(destination) {
  const wav = readFileSync(fixture);
  assert.equal(wav.toString("ascii", 0, 4), "RIFF");
  assert.equal(wav.toString("ascii", 8, 16), "WAVEfmt ");
  assert.equal(wav.readUInt16LE(20), 1);
  assert.equal(wav.readUInt16LE(22), 1);
  assert.equal(wav.readUInt32LE(24), 16_000);
  assert.equal(wav.readUInt16LE(34), 16);
  const data = wav.indexOf("data", 36);
  assert.ok(data >= 36);
  const header = wav.subarray(0, data + 8);
  const speech = wav.subarray(header.length);
  assert.equal(speech.length, wav.readUInt32LE(data + 4));
  const audio = Buffer.concat([speech, Buffer.alloc(tailMs * 32 - speech.length), speech]);
  header.writeUInt32LE(audio.length, data + 4);
  header.writeUInt32LE(header.length + audio.length - 8, 4);
  writeFileSync(destination, Buffer.concat([header, audio]));
  return Math.round(audio.length / 32);
}

const requests = [];
function request(modelId, fields) {
  requests.push({ request_id: requests.length + 1, model_id: modelId, ...fields });
}
function installed(id) {
  return existsSync(path.join(path.resolve(dataDir), "models", localModels[id], "installed.json"));
}
const ids = selectedIds.length ? selectedIds : Object.keys(localModels).filter(installed);
assert.ok(ids.length, "No installed local speech models found in the test profile.");
for (const id of ids) assert.ok(Object.hasOwn(localModels, id), `Unknown local model ${id}`);
const temporary = mkdtempSync(path.join(tmpdir(), "clovy-local-speech-"));
const longFixture = path.join(temporary, "long-pt.wav");
let durationMs;
try {
  if (ids.includes(nano)) durationMs = writeLongFixture(longFixture);
  run();
} finally {
  rmSync(temporary, { recursive: true, force: true });
}

function run() {
  for (const id of ids) {
    const rootDir = path.join(path.resolve(dataDir), "models", localModels[id]);
    const directory = id === nano ? path.join(rootDir, "q8") : rootDir;
    assert.ok(installed(id), `Install ${id} in the test profile.`);
    request(id, { op: "load", model_dir: directory });
    request(id, { op: "transcribe", audio_path: fixture, language: "pt" });
    request(id, { op: "transcribe", audio_path: fixture, language: "pt" });
    request(id, { op: "load", model_dir: directory, expect_reuse: true });
    if (id === nano) {
      request(id, { op: "transcribe", audio_path: fixture, language: null });
      request(id, { op: "transcribe", audio_path: longFixture, language: "pt-BR" });
    }
    request(id, { op: "unload" });
    request(id, { op: "transcribe", audio_path: fixture, language: "pt", expect_unloaded: true });
  }
  const result = spawnSync(executable, [], {
    input: `${requests.map(({ expect_reuse, expect_unloaded, ...request }) => JSON.stringify(request)).join("\n")}\n`,
    encoding: "utf8",
    timeout: 360_000,
    maxBuffer: 4 * 1024 * 1024,
  });
  assert.equal(result.status, 0, result.error?.message ?? result.stderr);
  const responses = result.stdout
    .trim()
    .split("\n")
    .map((line) => JSON.parse(line));
  assert.equal(responses.length, requests.length);
  for (const [index, response] of responses.entries()) {
    const request = requests[index];
    assert.equal(response.request_id, request.request_id);
    assert.equal(response.model_id, request.model_id);
    if (request.expect_unloaded) {
      assert.equal(response.ok, false);
      assert.match(response.error, /Load the requested model/);
      continue;
    }
    assert.equal(response.ok, true, response.error);
    if (request.op === "load") assert.equal(response.reused, request.expect_reuse ?? false);
    if (request.op === "transcribe") {
      assert.match(response.text.toLocaleLowerCase("pt-BR"), /reunião/);
      assert.match(response.text.toLocaleLowerCase("pt-BR"), /português/);
      assert.ok(Number.isSafeInteger(response.duration_ms) && response.duration_ms > 0);
      assert.ok(Array.isArray(response.tokens) && response.tokens.length > 0);
      if (request.model_id === nano) {
        assert.equal(response.language, request.language ? "pt" : null);
        assert.equal(
          response.duration_ms,
          request.audio_path === longFixture ? durationMs : durationMs - tailMs,
        );
        if (request.audio_path === longFixture) {
          const text = response.text.toLocaleLowerCase("pt-BR");
          assert.ok(text.match(/reunião/g)?.length >= 2);
          assert.ok(text.match(/português/g)?.length >= 2);
          assert.ok(response.tokens.some((token) => token.start_ms < durationMs - tailMs));
          assert.ok(
            response.tokens.some(
              (token) => token.start_ms >= tailMs && token.end_ms > token.start_ms,
            ),
          );
        }
      }
      for (const token of response.tokens) {
        assert.equal(typeof token.t, "string");
        assert.ok(Number.isSafeInteger(token.start_ms) && token.start_ms >= 0);
        assert.ok(Number.isSafeInteger(token.end_ms) && token.end_ms >= token.start_ms);
        assert.ok(token.end_ms <= response.duration_ms);
      }
    }
  }
  console.log(JSON.stringify(responses, null, 2));
}
