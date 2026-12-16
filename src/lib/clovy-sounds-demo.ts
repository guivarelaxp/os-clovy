import { playRecordingSound } from "./recording-sounds";

export type ClovySoundsDemoApi = {
  dispose: () => void;
};

type ClovySoundsDemoCommand = "all" | "recording" | "start" | "pause" | "stop";

const HELP = [
  "Clovy sound family:",
  '  __clovySounds("all")         recording cues in sequence',
  '  __clovySounds("recording")   start, pause, stop',
  '  __clovySounds("start")       recording started',
  '  __clovySounds("pause")       recording paused',
  '  __clovySounds("stop")        recording stopped',
].join("\n");

const RECORDING_SEQUENCE = [
  { delayMs: 0, play: () => playRecordingSound("start") },
  { delayMs: 900, play: () => playRecordingSound("pause") },
  { delayMs: 1800, play: () => playRecordingSound("stop") },
] as const;

export function registerClovySoundsDemo(): ClovySoundsDemoApi {
  let timers: number[] = [];

  function cancelSequence() {
    for (const timer of timers) window.clearTimeout(timer);
    timers = [];
  }

  function playSequence(sequence: ReadonlyArray<{ delayMs: number; play: () => unknown }>) {
    cancelSequence();
    for (const step of sequence) {
      if (step.delayMs === 0) {
        step.play();
      } else {
        timers.push(window.setTimeout(step.play, step.delayMs));
      }
    }
  }

  const run = (command?: ClovySoundsDemoCommand) => {
    switch (command) {
      case "all":
      case "recording":
        playSequence(RECORDING_SEQUENCE);
        return "Playing recording start, pause, and stop.";
      case "start":
      case "pause":
      case "stop":
        cancelSequence();
        playRecordingSound(command);
        return `Playing recording ${command}.`;
      default:
        cancelSequence();
        return HELP;
    }
  };

  (window as unknown as { __clovySounds?: typeof run }).__clovySounds = run;

  return {
    dispose() {
      cancelSequence();
      (window as unknown as { __clovySounds?: typeof run }).__clovySounds = undefined;
    },
  };
}
