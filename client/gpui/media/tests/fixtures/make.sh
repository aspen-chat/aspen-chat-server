#!/usr/bin/env bash
# Writes the files `aspen_client_media`'s tests play, with FFmpeg (its libx264, libx265, libvpx,
# libaom, libopus, libvorbis, and libmp3lame encoders), into this directory. The files are kept in
# the repository, so the tests need no encoder; run this again only to change one.
#
# Each sound is a 440 Hz tone two seconds long. Each video is three seconds of black at 30 frames
# a second with a white frame starting at 0.5, 1.5, and 2.5 seconds, and, where it has sound, a
# 1 kHz beep 40 ms long starting at the same moments in otherwise silence: the sync checks find
# each flash and each beep and compare when they are shown and heard.
set -euo pipefail
cd "$(dirname "$0")"

ffmpeg() { command ffmpeg -hide_banner -loglevel error -y "$@"; }

tone="sine=frequency=440:sample_rate=48000:duration=2"
ffmpeg -f lavfi -i "$tone" -ac 1 -c:a libmp3lame -b:a 32k tone.mp3
ffmpeg -f lavfi -i "$tone" -ac 1 -c:a aac -b:a 32k tone.m4a
ffmpeg -f lavfi -i "$tone" -ac 1 -c:a libvorbis -q:a 0 tone.ogg
ffmpeg -f lavfi -i "$tone" -ac 1 -c:a libopus -b:a 24k tone.opus
ffmpeg -f lavfi -i "sine=frequency=440:sample_rate=8000:duration=2" -ac 1 -c:a pcm_s16le tone.wav
ffmpeg -f lavfi -i "$tone" -ac 1 -c:a flac -sample_fmt s16 tone.flac
# A recording made as it is streamed, as a browser's MediaRecorder writes one: no length.
ffmpeg -f lavfi -i "$tone" -ac 1 -c:a libopus -b:a 24k -live 1 -f webm unknown-length.webm
# Stereo, its channels different, so a downmix or a swap is told.
ffmpeg -f lavfi -i "sine=frequency=440:sample_rate=44100:duration=2" \
  -f lavfi -i "sine=frequency=880:sample_rate=44100:duration=2" \
  -filter_complex "[0][1]amerge=inputs=2" -c:a aac -b:a 64k stereo.m4a

flashes="color=black:size=64x48:rate=30:duration=3,drawbox=color=white:t=fill:enable='lt(mod(t-0.5\,1)\,0.02)'"
beeps="aevalsrc='if(lt(mod(t-0.5\,1)\,0.04)\,0.8*sin(2*PI*1000*t)\,0)':sample_rate=48000:duration=3"
ffmpeg -f lavfi -i "$flashes" -f lavfi -i "$beeps" -c:v libx264 -profile:v high -bf 2 -g 30 \
  -pix_fmt yuv420p -c:a aac -b:a 32k -ac 1 -movflags +faststart sync-h264.mp4
# The index at the end, as a phone's camera writes it, so it is read from there.
ffmpeg -f lavfi -i "$flashes" -f lavfi -i "$beeps" -c:v libx264 -profile:v main -g 30 \
  -pix_fmt yuv420p -c:a aac -b:a 32k -ac 1 sync-h264-index-last.mov
ffmpeg -f lavfi -i "$flashes" -f lavfi -i "$beeps" -c:v libvpx-vp9 -b:v 50k -g 30 \
  -pix_fmt yuv420p -c:a libopus -b:a 24k -ac 1 sync-vp9.webm
ffmpeg -f lavfi -i "$flashes" -f lavfi -i "$beeps" -c:v libvpx -b:v 50k -g 30 \
  -c:a libvorbis -q:a 0 -ac 1 sync-vp8.webm
ffmpeg -f lavfi -i "$flashes" -f lavfi -i "$beeps" -c:v libaom-av1 -cpu-used 8 -b:v 50k -g 30 \
  -pix_fmt yuv420p -c:a libopus -b:a 24k -ac 1 sync-av1.webm
ffmpeg -f lavfi -i "$flashes" -c:v libx265 -tag:v hvc1 -g 30 -pix_fmt yuv420p \
  -x265-params log-level=error flashes-hevc.mov
# A picture alone, which plays on the system's clock.
ffmpeg -f lavfi -i "$flashes" -c:v libvpx-vp9 -b:v 50k -g 30 -pix_fmt yuv420p flashes-vp9.webm
# Theora, which no decoder here reads.
ffmpeg -f lavfi -i "$flashes" -c:v libtheora -q:v 1 flashes-theora.ogv
