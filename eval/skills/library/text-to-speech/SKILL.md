---
name: text-to-speech
description: "Turn text into spoken audio with QwenCloud TTS through the qwenlake CLI; choose voices, format and speed."
metadata:
  tags: tts, speech, audio, voice
---

# Text to speech

## Speak
`qwenlake tts "Build finished" --play`
## Save
`qwenlake tts --file notes.txt --out notes.mp3 --voice longanhuan_v3.6`
## Options
Formats mp3, wav, pcm; sample rates up to 48 kHz.
