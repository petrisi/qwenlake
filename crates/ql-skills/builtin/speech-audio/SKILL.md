---
name: speech-audio
description: Turn text into speech (qwen-audio-3.0-tts-plus) or transcribe audio recordings to text (qwen-audio-3.0-asr-flash) with the qwenlake CLI. Use when the user wants something read aloud, a narration or voice file, or a transcript of an audio file or voice memo.
metadata:
  tags: tts, text to speech, voice, narration, read aloud, asr, transcribe, transcript, speech recognition, audio
---

# Speech and audio

## Text to speech

```sh
qwenlake tts "<text>" [--voice longanlingxin] [--format mp3] [--rate 1.0] [--instruction "calm, warm"] [--out file.mp3]
qwenlake tts --file notes.txt --out notes.mp3
```

Voices: `longanlingxin` (female, default), `longanlufeng` (male) — both Chinese and English;
English-only: `qwen-audio-3.0-tts-plus-loongolivialin` (female),
`qwen-audio-3.0-tts-plus-loongjameszhao` (male, newsreader). Formats: mp3, wav, opus, pcm.
Unusual invented words may be skipped; spell them phonetically if needed.

## Speech to text

```sh
qwenlake asr recording.m4a [--language en]
```

Accepts mp3, wav, m4a, ogg/opus, flac, webm, aac; at most 5 minutes per file (split longer
recordings first, e.g. `ffmpeg -i in.mp3 -f segment -segment_time 280 -c copy part%02d.mp3`).
The transcript is printed to stdout.
