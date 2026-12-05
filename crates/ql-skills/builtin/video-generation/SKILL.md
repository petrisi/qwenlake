---
name: video-generation
description: Generate short videos from text or from a first-frame image with QwenCloud video models (wan3.0-video, happyhorse-1.1-t2v/i2v) via the qwenlake CLI. Use when the user wants a video clip, animation, or an image brought to life.
metadata:
  tags: video, clip, animation, movie, generate, wan, happyhorse, text-to-video, image-to-video
---

# Video generation

```sh
qwenlake gen video "<prompt>" [--resolution 720P] [--duration 5] [--ratio 16:9] [--no-audio]
qwenlake gen video "<motion description>" --image first_frame.png     # image-to-video
```

Videos take about 1–5 minutes. The command polls and downloads the MP4 (`[artifact] <path>`);
run it with a shell `timeout_secs` of 900. For long jobs use `--detach`, keep working, and later
run `qwenlake gen status <task_id> --wait`.

## Choosing settings

- Default model wan3.0-video: 2–30 s, 480P/720P/1080P, generates a soundtrack unless `--no-audio`.
- happyhorse-1.1-t2v: 3–15 s, no audio. happyhorse-1.1-i2v is used automatically with `--image`
  (output follows the image's aspect ratio).
- Cost grows with resolution and duration: start with 480P/720P and short clips for drafts.

## Prompts

Describe the shot: subject and action, camera (static, slow pan, dolly-in), setting, lighting,
style, and pacing. One clear action per clip works best.

Result URLs expire after 24 h; the CLI downloads immediately into the session artifacts folder.
