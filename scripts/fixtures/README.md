# Video playback fixtures

`video-smoke.mp4` and `video-smoke.mov` are synthetic 8-second, 64×32, 10fps
H.264 baseline videos with silent AAC audio. They exercise native playback without
network access, private media, or audible sound. The files are about 14KB each.
Tests use the committed files and do not require FFmpeg.

To regenerate:

```sh
ffmpeg -f lavfi -i testsrc2=size=64x32:rate=10 \
  -f lavfi -i anullsrc=r=44100:cl=mono -t 8 \
  -c:v libx264 -profile:v baseline -pix_fmt yuv420p -g 10 -crf 30 \
  -c:a aac -b:a 16k -movflags +faststart scripts/fixtures/video-smoke.mp4
ffmpeg -i scripts/fixtures/video-smoke.mp4 -c copy -movflags +faststart \
  scripts/fixtures/video-smoke.mov
```
