const INTERFACE_SOUND_PATHS = {
  recordStart: "/sounds/record-start.mp3",
  recordPause: "/sounds/record-pause.mp3",
  recordStop: "/sounds/record-end.mp3",
} as const;

export type InterfaceSound = keyof typeof INTERFACE_SOUND_PATHS;
let audioConstructor: typeof Audio | undefined;
const audioElements = new Map<InterfaceSound, HTMLAudioElement>();
let activePlayback: HTMLAudioElement | undefined;
function syncAudioConstructor() {
  if (typeof Audio === "undefined") return;
  if (audioConstructor !== Audio) {
    audioElements.clear();
    activePlayback = undefined;
    audioConstructor = Audio;
  }
  return Audio;
}

function getAudio(sound: InterfaceSound) {
  if (!syncAudioConstructor()) return;

  const cachedAudio = audioElements.get(sound);
  if (cachedAudio) return cachedAudio;

  const audio = new Audio(INTERFACE_SOUND_PATHS[sound]);
  audio.preload = "auto";
  audio.volume = 0.7;
  audio.load();
  audioElements.set(sound, audio);
  return audio;
}

export function preloadInterfaceSounds(sounds: readonly InterfaceSound[]) {
  for (const sound of sounds) getAudio(sound);
}

export function playInterfaceSound(sound: InterfaceSound) {
  if (!syncAudioConstructor()) return false;
  const audio = getAudio(sound);
  if (!audio) return false;

  if (activePlayback) {
    activePlayback.pause();
    activePlayback.currentTime = 0;
    activePlayback = undefined;
  }

  const playbackAudio = audio.cloneNode(true) as HTMLAudioElement;
  playbackAudio.volume = 0.7;
  playbackAudio.currentTime = 0;
  activePlayback = playbackAudio;
  playbackAudio.addEventListener(
    "ended",
    () => {
      if (activePlayback === playbackAudio) activePlayback = undefined;
    },
    { once: true },
  );

  void playbackAudio
    .play()
    .catch(() => {
      // Browsers and webviews may reject autoplay. The underlying action continues.
    })
    .finally(() => {
      if (playbackAudio.paused && activePlayback === playbackAudio) {
        activePlayback = undefined;
      }
    });
  return true;
}
