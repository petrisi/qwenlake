---
name: image-generation
description: Generate or edit images with QwenCloud image models (qwen-image-3.0-pro, wan2.7-image, wan2.7-image-pro) via the qwenlake CLI, then look at the result. Use when the user wants a picture, illustration, icon, mockup, diagram-like art, or wants an existing image changed.
metadata:
  tags: image, picture, illustration, generate, edit, art, qwen-image, wan, design
---

# Image generation

```sh
qwenlake gen image "<prompt>" [--size 1024*1024] [--n 1] [--seed 42] [--model ...]
qwenlake gen image "<what to change>" --image input.png        # edit / use as reference
```

Each saved file is printed as `[artifact] <path>`; the user sees it inline. Generation takes
20–60 s; run with a shell timeout of at least 180 s.

## Models

| model | strengths | size values |
|---|---|---|
| qwen-image-3.0-pro (default) | best prompt following, text rendering in images, editing with 1–3 images | `W*H`, e.g. `1024*1024`, `1536*1024`, `1024*1536`, `1920*1080`; supports `--negative` |
| wan2.7-image | fast (~20 s), painterly/illustrative, up to 9 reference images | `1K`, `2K` (default) or `W*H` |
| wan2.7-image-pro | highest detail, `4K` for text-to-image | `1K`, `2K`, `4K` |

## Writing prompts

Describe subject, setting, composition, style (photo, watercolor, flat vector, 3D render),
lighting and mood. Put exact text to render in quotes. qwen-image rewrites short prompts
automatically; pass `--no-extend` to keep yours verbatim.

## Check the result

Look at the image before reporting: `read <path>` shows it to you (vision). If it misses the
brief, adjust the prompt (or `--seed`) and regenerate. Copy the final file where the user wants it
(`cp <artifact> <project path>`); artifacts live in a per-session folder.
