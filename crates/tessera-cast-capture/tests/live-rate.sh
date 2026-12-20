#!/usr/bin/env bash
# Run from any directory on a machine with a VA-API H.264 encoder.
set -euo pipefail
cd "$(dirname "$0")"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cc -std=gnu11 -Wall -Wextra -Werror -Wno-unused-parameter -Wl,--wrap=pw_stream_queue_buffer live-rate.c \
    $(pkg-config --cflags --libs libpipewire-0.3 libva libdrm libavcodec libavutil libswscale gbm) -o "$work/live-rate"
for mode in 720p60 1080p30; do
    timeout 15 "$work/live-rate" "$mode" > "$work/frames"
    python3 - "$work/frames" > "$work/video.h264" <<'PY'
import re
import struct
import sys

with open(sys.argv[1], 'rb') as stream:
    for index in range(120):
        status, queued, age, upload, encode, length = struct.unpack('>BQIIII', stream.read(25))
        assert queued and bool(status & 128) == (index == 29)
        rate = status & 127
        assert rate == (4, 2, 1, 4)[index // 30]
        frame = stream.read(length)
        assert len(frame) == length
        if index % 30 == 0:
            types = {unit[0] & 31 for unit in re.split(b'\x00\x00\x01', frame)[1:]}
            assert {7, 8, 5} <= types, (index, types)
        sys.stdout.buffer.write(frame)
    assert not stream.read(1)
PY
    ffmpeg -v error -xerror -i "$work/video.h264" -f null -
    ffmpeg -v error -xerror -i "$work/video.h264" -frames:v 2 -vf crop=2:2 \
        -pix_fmt rgb24 -f rawvideo - | python3 -c '
import sys
pixels = sys.stdin.buffer.read()
assert len(pixels) == 24
for i in range(0, len(pixels), 3):
    r, g, b = pixels[i:i+3]
    assert r >= 230 and g < 25 and b < 25, (i // 12, r, g, b)
'
    test "$(ffprobe -v error -count_frames -select_streams v:0 -show_entries stream=nb_read_frames \
        -of csv=p=0 "$work/video.h264")" = 120
    echo "$mode decoded 120 pictures across 4 → 2 → 1 → 4 Mbps with inline SPS/PPS and IDR at every transition."
done
