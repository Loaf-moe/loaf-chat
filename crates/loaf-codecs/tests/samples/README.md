# Sample streams

Five frames each of ffmpeg's `testsrc2` at 128 by 72, for the decoder
tests. Made with ffmpeg 8.1.1:

```sh
ffmpeg -f lavfi -i "testsrc2=size=128x72:rate=30" -frames:v 5 -pix_fmt yuv420p -c:v libvpx     -b:v 200k -g 30 vp8.ivf
ffmpeg -f lavfi -i "testsrc2=size=128x72:rate=30" -frames:v 5 -pix_fmt yuv420p -c:v libvpx-vp9 -b:v 200k -g 30 vp9.ivf
ffmpeg -f lavfi -i "testsrc2=size=128x72:rate=30" -frames:v 5 -pix_fmt yuv420p -c:v libsvtav1  -b:v 200k -g 30 av1.ivf
```

The mean luma the tests expect of each first frame is what ffmpeg itself
decodes it to, read from the raw luma plane (the first 128 x 72 bytes):

```sh
ffmpeg -i vp8.ivf -frames:v 1 -f rawvideo -pix_fmt yuv420p first.yuv
```

VP8: 97.30. VP9: 97.31. AV1: 97.27.
