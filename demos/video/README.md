# Launch demos

The clips in `docs/demos/`, made with [fframes](https://github.com/dmtrKovalenko/fframes)
(Skia on Metal): 1200x750 at 20 fps. Each one is a headless recording of the real launcher,
framed on a Tokyo Night backdrop with a caption and the keys being pressed.

| file | what |
| --- | --- |
| `src/lib.rs` | the framing: backdrop, caption, window, keycaps, theme tour |
| `src/main.rs` | the command line (`fframes::cli`) and the `--demo` flag |
| `media/` | the font and theme stills, compiled in |
| `footage/` | the recordings from `../record.sh` (not committed; read at runtime) |
| `../scripts/*.json` | the input scripts; the keycaps are read from them too |

## Make them again

```sh
# from the repo root
cargo build --release -p launch-app --features launch-app/tooling
./demos/record.sh            # uses a throwaway LAUNCH_DATA_DIR, never your real data

cd demos/video
for d in answers clipboard snippets define emoji system ports themes; do
    cargo run --release -- --demo "$d" render -o "../../docs/demos/$d.mp4"
done
```

The README shows GIFs, since GitHub doesn't play `.mp4` files from the repo. Make them from
the clips (ffmpeg):

```bash
cd docs/demos
for f in *.mp4; do
    ffmpeg -y -i "$f" -vf "fps=12,scale=640:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=128:stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle" "${f%.mp4}.gif"
done
```

`cargo run --release -- --demo answers strip -n 12` writes a contact sheet, and
`preview 0s` opens the real-time player.

fframes always muxes an audio track when it joins the rendered chunks, so it can't write
GIF, APNG or animated WebP; the clips are silent H.264 MP4s.
