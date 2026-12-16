// Release checks run both directly under node --test and in the Vitest suite.
import * as vitest from "vitest";

export const { expect } = vitest;
export const { describe, it, afterEach } = process.env.NODE_TEST_CONTEXT
  ? process.getBuiltinModule("node:test")
  : vitest;
