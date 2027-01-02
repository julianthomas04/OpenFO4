# Audio and video

The audio lane converts the game's sound, music and spoken dialogue lines to FLAC,
and the engine finds each sound by its original path in the archive. A dialogue
line is a `.fuz` file in a voice archive: a short header, a lip-sync
block and an xWMA file. The installer drops the lip-sync block and converts the
xWMA file like any other sound. The `voice_files` table of `data.db` maps each
dialogue response, by INFO form key, voice type and response number, to its FLAC
file, filled from the archive's file list. Voice files whose names are no
dialogue response are converted but have no row. Conversion runs through ffmpeg
as a separate process. The binary is built from Librempeg, a fork of ffmpeg, by
`tools/librempeg`.

The video lane converts the game's Bink2 videos, a video format by RAD, to MP4.
Bink2 is decoded by a separate program, `tools/bink2-decoder`, which
runs as a child process. It exists because ffmpeg can't decode Bink2, and
keeping it separate also keeps its licence separate.
