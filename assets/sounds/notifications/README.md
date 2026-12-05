# Notification sounds

Derived from [Kenney Interface Sounds 1.0](https://kenney.nl/assets/interface-sounds),
licensed CC0. The original license is included in LICENSE.txt.

- Soft message (`chime.wav`): confirmation_001.ogg
- Low message (`bell.wav`): question_004.ogg
- Soft pop (`bubble.wav`): drop_003.ogg
- Quiet tap (`ping.wav`): select_002.ogg
- Double pop (`warm.wav`): drop_002.ogg followed by drop_003.ogg, 140 ms apart

The filenames preserve existing saved preference IDs. Samples are mono 48 kHz
PCM16 WAVs with filtered highs/rumble, trimmed silence, gentle attack/release,
matched active RMS, a peak ceiling and silent padding to avoid clicks.
No additional codecs, network access or platform sound files are needed.

To reproduce, install ffmpeg, numpy and scipy, extract the original pack and run:

```sh
python scripts/prepare-notification-sounds.py /path/to/extracted/pack
```
