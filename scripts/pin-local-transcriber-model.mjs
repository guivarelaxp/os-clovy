#!/usr/bin/env node
// Metadata only for LFS weights. Small Git blobs are hashed in memory, never installed.
import { createHash } from "node:crypto";
import { writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const model = process.argv[2] ?? "parakeet-ultra";
const nano = model === "cohere-transcribe-2.0-nano";
if (!nano && model !== "parakeet-ultra") throw new Error(`Unknown model: ${model}`);
const repository = `FluidInference/${model}-coreml`;
const revision = nano
  ? "79acae34e5ca9a7f6c21615788db8fd67305423e"
  : "95eaa59a39d4394f047a4dc5cce480388a60d1b6";
const suffix = nano ? "-cohere-nano" : "";
const components = nano
  ? [
      "f16/cohere_encoder_v3.mlmodelc/",
      "f16/cohere_decoder_cache_external_v4.mlmodelc/",
      "f16/cohere_alignment_head.mlmodelc/",
      "f16/alignment_tokenizer.json",
      "f16/vocab.json",
    ]
  : [
      "Preprocessor.mlmodelc/",
      "Encoder.mlmodelc/",
      "Decoder.mlmodelc/",
      "JointDecisionv3.mlmodelc/",
      "parakeet_vocab.json",
    ];
function matches(file, component) {
  return component.endsWith("/") ? file.startsWith(component) : file === component;
}
const prefix = `https://huggingface.co/${repository}/resolve/${revision}`;
let url = `https://huggingface.co/api/models/${repository}/tree/${revision}?recursive=true&expand=true`;
const entries = [];
while (url) {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`Tree API: ${response.status}`);
  entries.push(...(await response.json()));
  url = response.headers.get("link")?.match(/<([^>]+)>; rel="next"/)?.[1];
}
const files = [];
for (const entry of entries
  .filter(
    (item) => item.type === "file" && components.some((component) => matches(item.path, component)),
  )
  .sort((a, b) => a.path.localeCompare(b.path, "en"))) {
  let sha256 = entry.lfs?.oid;
  if (!sha256) {
    if (entry.size > 8_000_000) throw new Error(`${entry.path}: expected LFS metadata`);
    const response = await fetch(`${prefix}/${entry.path}`);
    if (!response.ok) throw new Error(`${entry.path}: ${response.status}`);
    const bytes = Buffer.from(await response.arrayBuffer());
    if (bytes.length !== entry.size) throw new Error(`${entry.path}: size differs`);
    const gitHash = createHash("sha1").update(`blob ${bytes.length}\0`).update(bytes).digest("hex");
    if (gitHash !== entry.oid) throw new Error(`${entry.path}: Git object differs`);
    sha256 = createHash("sha256").update(bytes).digest("hex");
  }
  if (!/^[a-f0-9]{64}$/.test(sha256)) throw new Error(`${entry.path}: invalid SHA-256`);
  files.push({ path: entry.path, bytes: entry.size, sha256 });
}
for (const component of components) {
  if (!files.some((file) => matches(file.path, component))) throw new Error(`Missing ${component}`);
}
const manifest = {
  repository,
  revision,
  license: nano ? "Apache-2.0" : "CC-BY-4.0",
  total_bytes: files.reduce((sum, file) => sum + file.bytes, 0),
  files,
};
if (nano && (files.length !== 17 || manifest.total_bytes !== 942_511_868)) {
  throw new Error(`Unexpected f16 package for ${model}`);
}
writeFileSync(
  path.join(root, `src-tauri/resources/local-transcriber-model${suffix}.json`),
  `${JSON.stringify(manifest, null, 2)}\n`,
);
console.log(`${files.length} files; ${manifest.total_bytes} bytes; revision ${revision}`);
