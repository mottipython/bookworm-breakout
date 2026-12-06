# Web app tour video

`web-tour.mp4` is a tour of Bookworm, the self-hosted Docker web app (bookworm-arr 1.0). The poster frame is
`art/web-tour-poster.webp`.

- Length: 59.9 s. Size: 4.0 MB (3,954,699 bytes).
- Format: 1280x720, H.264 (High profile, yuv420p), 30 fps, AAC stereo robot narration (espeak-ng, voice en-us+m3, speed 150, pitch 45, one line per caption, loudness -18 LUFS), `+faststart` for streaming.

## What it shows

1. The first-run password page with the hero art. Caption: "Your books. Your server. Your rules."
2. The napping worm, then "Show me my books!" fills the shelf with twelve public-domain classics.
3. Search ("sherlock", then the "spooky" tag), then the "Still locked up" filter.
4. Three books picked and "Bust 'em all out!": the busy sprite chews its padlock, the log runs, and each finished
   book drops confetti before the "Done!" wink.
5. The Library card tab.
6. The Gear up settings.
7. End card: "Bookworm 1.0 · ghcr.io/mottipython/bookworm-arr".

## How it was made

It was recorded from a throwaway local server with no Audible account. The books, ASINs and covers are made up
(the covers were drawn for the video). The shelf list, the job's log lines, the account label and the folder paths
were filled in at capture time, so nothing contacted Amazon. The captions, pans and crossfades were added afterwards.

## Suggested markup

```html
<video controls playsinline preload="none" poster="art/web-tour-poster.webp" width="1280" height="720">
  <source src="web-tour.mp4" type="video/mp4">
  Your browser can't play this video. <a href="web-tour.mp4">Download the web app tour</a> instead.
</video>
```

This uses the same pattern as the existing desktop tour (`tour.mp4`) in `index.html`. It fits next to it or under
the Docker section.
