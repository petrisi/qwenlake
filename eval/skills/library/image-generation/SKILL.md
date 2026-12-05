---
name: image-generation
description: "Generate and edit images with QwenCloud models (qwen-image, wan image) through the qwenlake CLI; choose size, seed and prompts."
metadata:
  tags: image, generation, picture, qwen-image, wan, art
---

# Image generation

## Generate
`qwenlake gen image "a lighthouse at dusk, watercolor" --size 1024*1024`
## Edit
Pass a reference image: `--image input.png "make the sky stormy"`
## Tips
Be concrete about style, lighting and composition; fix `--seed` to iterate.
