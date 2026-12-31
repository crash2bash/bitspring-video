# BitSpring Video reference

[Overview](README.md) · [Mac build](#building-mac) · [Windows build](#building-windows) · [Android TV build](#building-android-tv) · [Commands and keys](#running) · [HDR modes](#hdr-modes)

[Mac playback](#mac-playback) · [Local files](#local-files) · [Windows](#windows) · [Android TV](#android-tv) · [TV sharing](#films-from-the-computer-on-the-television) · [Dolby Vision on Mac](#dolby-vision-on-mac) · [Source layout](#layout)

A video player built around one thing: showing HDR the way it was graded, on the display that is
actually connected.

It reads what the display can do (its EDID and the operating system's live HDR state), reads
everything the file says about itself (HDR10 mastering data, HDR10+ and Dolby Vision dynamic
metadata), and maps one to the other in the player with [libplacebo](https://libplacebo.org),
the renderer behind mpv and VLC. The terminal reports the source, requested mapping and
negotiated surface. Actual panel brightness depends on the OS and display.

## Mac playback

- 4K HEVC / H.264 / AV1 / VP9 and whatever else FFmpeg decodes, on the video decoder (VideoToolbox)
- HDR10 and HLG playback on a 10-bit HDR surface, normally BT.2020 PQ. The Mac renderer
  clears the Metal layer’s EDR tone-mapping metadata before acquiring an encoded drawable.
  This also clears stale metadata when switching back to SDR.
- HDR mapped down to SDR when the display is SDR or has HDR switched off, with a note saying so
- SDR stays SDR unless its highlights are switched to be raised. On a Mac with HDR active and a reported black level at or below 0.001 cd/m²,
  BT.1886 uses a near-zero target black. Other displays keep libplacebo’s default contrast.
- Display detection: HDR on/off, peak and black level, gamut; rechecked every second while playing

### Audio and frame pacing

- Sound: every codec FFmpeg decodes (AAC, AC-3, E-AC-3, DTS, TrueHD, FLAC, Opus ...), on the
  output the system uses or one chosen in the settings, at the track's own sample rate when the
  device offers it; more channels than the device has are mixed down. A chosen output is kept
  between runs; while it is unplugged or switched off the system's plays, and the settings say so.
  Changing it while a film plays moves the sound over with a pause of about half a second
- The picture follows the sound device's clock, so sound is never stretched or dropped to keep
  sync, and is drawn for the moment it will be seen rather than the moment it is drawn. Measured
  on the Mac (`scripts/sync-check.sh`): a flash within a display refresh or two of its beep
- Each picture has its refreshes of the display to itself wherever a whole number of them
  fits one (film at 24 or 23.976 on 120 Hz, 30 and 60 on 60 or 120, 120 on 120): the time
  pictures are drawn for goes on by exactly one refresh at a time and the sound's clock only
  steers it (`crates/player/src/pace.rs`). Measured on a 120 Hz display: of 669 pictures of a
  4K film at 24 frames, 663 were on screen for five refreshes each and the rest stood in for
  six refreshes the GPU missed, where before 491 of 548 were; 1071 of 1071 at 120 frames had
  their one refresh. Where no whole number fits (24 on 60 Hz, 25 or 50 on 120) two
  neighbours are still mixed for the refresh they share, each counting for the time it is due
- On external Mac displays at 90 Hz or higher, progressive films with at least three whole
  refreshes per picture can keep the last drawable for repeats. A display link paces the
  renderer. Active subtitles, blended frames and display changes use regular presentation.
  Pausing a local file lets the renderer sleep until a command or a change to the picture.
- Seek previews use a separate three-thread decoder, released after ten idle seconds.
  The main decoder keeps its own thread settings.
- On the Mac, where the settings say so (off unless asked for), a film that fills the screen
  has the display run at a whole multiple of its frame rate, where the display has one at
  the size it is at: 25 and 50 frames on 100 or 50 Hz, 23.976 on 119.88, 47.95 or 23.976, 24
  on 120, 48 or 24, 29.97 and 59.94 on 119.88 or 59.94 (`crates/display/src/rate.rs`). The
  fastest that suits and is no faster than the display runs already is taken, so nothing more
  is asked of the cable than it carries. 120.00 is not taken for 23.976, nor 24 for it:
  that is the one picture in a thousand this is for. The display goes back to its own rate
  when the film ends or stops, the window leaves full screen or the player quits, and goes
  from one rate to another directly when a film of another rate follows. The change is made
  for this program alone, so the system undoes it even if the player is killed
  (`crates/display/src/modes.rs`). Only the rate changes: size, scaling and HDR stay, and a
  mode that turns out not to run at the rate it is called by, takes HDR away or will not be
  changed to is not used again, by that film or any other, while the display's other modes
  still are: with 100 Hz gone a film at 25 frames gets 50. What the display is made to suit
  is the pictures shown, the film's frames at the speed it is played at: film at 24 a
  quarter faster is 30 pictures a second, and a change of speed is decided for again. A
  display that will not go back to its own rate is not said to be back: it is asked again
  after two seconds and then twice as long each time, the film stopped for each asking and
  let go at once when nothing came of it. One that the system's settings have put in
  another mode meanwhile is left as they have it for as long as the same film plays at the
  same speed, and HDR that changed with their mode is not held against ours. A mode is
  remembered by the system's own number for it, so one refused at one size says nothing of
  the same rate at another (all of this has tests, with a display stood in for, and has
  not been seen to happen). `--displays` says what each display would be run at; a line
  beginning `Refresh:` says what was done as a film plays. Seen on a 4K monitor at 120 Hz
  (PG32UCDP): a film at 50 frames sent it to 100 Hz, two refreshes a picture, and back to
  120 at the end, on leaving full screen and on quitting; a film at 23.976 left it alone,
  with a line saying why. That monitor has timings at 119.88, 59.94 and 23.976 Hz, but
  macOS offers only its whole rates (the mode it calls 24 Hz was measured at 24.000), so
  there film at 23.976 still gets its sixth refresh every forty seconds. Not yet seen: a
  television, where macOS does offer those rates; the Mac's own screen. The screen is dark
  for a second or so as it changes, and the film waits for it: it is held, picture and
  sound, just before the change, and let go two seconds after the system has made it (0.8 s
  there), 2.8 s in all, to play on from the picture it stopped at. That goes for the way
  back too, when the window leaves full screen as the film plays. The hold is the player's
  own and no pause (`crates/player/src/standing.rs`): the film stands while it is paused or
  held, and what the user asked for is what it does once let go. One that was paused
  already stays paused, one paused during the wait stays so, by the key, a step of one
  picture or the sleep timer, and one set playing during the wait plays when the display
  is back. The two seconds are a guess at how
  long a display stays dark, which the Mac cannot be asked: right for that monitor, perhaps
  short for a television
- A paused picture is one picture: paused where two share a refresh, the one due for most
  of it is shown, not the two seen through each other

### Decoding and GPU load

- Decoding on the platform's video decoder; where it refuses a stretch of a file that software
  reads without complaint, software takes over at the same picture and the film goes on
- AV1 on the video decoder of a Mac that has one for it (M3 and later), with its film grain
  put on once: FFmpeg's first AV1 decoder is dav1d, which is software only, so AV1 never
  reached the hardware, and the hardware's pictures come with the grain already in them
- Seeking decodes only what the picture asked for leans on: the pictures before it that
  nothing leans on are left out by the decoder. To the end of ten seconds without a
  keyframe in a 4K HEVC film: 0.2 s where it took 0.5
- A GPU that misses a refresh for every picture (more than one refresh in twenty, for six
  seconds running) is asked for less: the film goes on at "balanced", then "fast", and the
  player says so, in its report and, on the Mac, in the settings beside the quality chosen.
  A hitch changes nothing, the next film starts at what was chosen, and choosing it once
  more there brings this film back to it. Where the upscaling network is at work it goes
  first (see "Upscaling" below), being the dearest thing asked of the GPU, and the quality
  is not lowered while the film is tried without it: one thing is changed at a time, so
  that what helped is known
- On the Mac the decoder's pictures are drawn from where it leaves them: their planes are
  given to the renderer as textures over the same memory (`crates/engine/c/vt_frames.m`), not
  copied out and sent to the GPU again. A 4K HDR film keeps half the memory it did (about
  620 MB instead of 1250) and the pictures on screen are the same to the last bit. Should a
  graphics device draw them wrong, `BSV_COPY_PICTURES=1` goes back to copying

### Subtitles and alternate audio

- Subtitles: text (SRT, ASS/SSA with its own styles and the fonts inside the file, WebVTT, MP4
  text) drawn by libass at the display's resolution; picture subtitles (Blu-ray PGS, DVD). In
  HDR, subtitle white sits at SDR white, not at the display's peak
- How subtitles look, in the settings: plain text (SRT, WebVTT, MP4 text) in white or yellow,
  outlined or on a dark box; styled ASS and picture subtitles keep their own look. All of
  them can stand higher above the bottom (up to a quarter of the picture), and text goes
  into the black bar below a film wider than the window, while signs placed on the picture
  stay on it (libass's margins). Tried on a 2.4:1 film in a 16:9 window
- Lines of plain text run in the direction of their first letter, each line of a subtitle by
  itself: in Hebrew and Arabic the closing question mark, the dash of a dialogue, brackets and
  numbers stand where a reader of those looks for them. A Hebrew line that begins with a Latin
  name is therefore still set from left to right, with its full stop at the wrong end; and a
  file whose marks were moved to the other end of the line by hand, for players that knew only
  one direction, now shows them there. ASS files keep the direction their styles ask for
- A line that began before the place a seek goes to is shown there, for as long as it has
  left: a song, a sign that stands through a scene, a line seeked into the middle of. In a
  Matroska file the text tracks being shown are gone back for (by the file's index, to the
  keyframe before the line: the last line begun before the place the seek lands on, and the
  one before the keyframe that one is reached from); an MP4 brings such a line itself.
  Picture subtitles are not gone back for, nor is a film that is being sent from another
  machine. With the subtitles set to come later than the film has them, the lines that fall
  within that delay before the place sought are still missing after a seek
- Two subtitle tracks at once, for two languages: a track of text chosen under "Also at the
  top" in the subtitles menu is shown at the top while the other stays at the bottom (inside
  the file or a file beside it; the top one is text only). The next file starts with a track
  in the same language at the top, when it has one inside it
- Subtitle files outside the video: those whose name begins with the video's (`film.srt`,
  `film.ru.ass`, `film [Group].ass`), beside it or up to three folders below it (`Subs/`,
  `RUS Subs/[Group]/`), with the fonts from a `Fonts` folder near them; and any subtitle
  file dropped on a video that is playing
- Subtitle files that are not UTF-8 are read as well. UTF-16 is known by its byte order mark. A
  file in an older character set (Windows-1251, KOI8-R, Windows-1250, Shift JIS, GBK and the
  others a system once had by its language) does not say which, so the set is guessed from its
  letters, as a browser does for an old page (`crates/engine/src/charset.rs`), and the log says
  what it was taken for. Few words give little to guess by, and there is no choosing the set by
  hand where the guess is wrong; UTF-16 without a mark is not read. A UTF-8 file with a few
  broken bytes stays UTF-8, those bytes shown as �, as long as its whole letters far outnumber
  them: one of two or three words may be taken for an older set. A file larger than 64 MB has
  to be UTF-8. A text track inside a film (SRT, ASS/SSA, WebVTT in Matroska) is looked at line
  by line, and a line that is not valid UTF-8 is taken for Windows-1251 or Windows-1252
  (`crates/engine/c/sub_text.c`). None of this needs FFmpeg's iconv, which the Android
  libraries are built without
- Sound files outside the video (a dubbing kept beside it: `film.mka`, `film.rus.ac3`,
  `RUS Sound/[Studio]/film.mka`), found by the same rule and listed with the video's own
  tracks; and any sound file dropped on a video that is playing. The file is read in step
  with the picture and stays with it through seeking, as closely as the video's own sound
  (`SOUND=beside scripts/sync-check.sh` measures it). One is put on unasked when the video has
  no sound, or none in the preferred language while the file is in it. The dubbing chosen
  for one episode is played with the next ones of its folder
- Choosing the sound track and the subtitle track

### Picture and seeking

- Interlaced video (DVD, television) has its fields made whole (bwdif, in libplacebo), and
  pixels that are not square (a 16:9 DVD is 720x576) are shown in the shape they were meant
  to have, the window included. The signal panel says when a video is interlaced
- The picture's place in the window: another shape (16:9, 4:3, 2.39:1, 1.85:1), cut down to
  a shape (a scope film kept in 16:9 loses its bars on a 21:9 screen), or filling the window
  with what does not fit cut away. Kept for the next files until the player is closed
- Small pictures over the seek bar, of the moment under the pointer: made from the keyframe
  before it by a reader of their own, so playback does not wait for them
- A frame saved whole as a PNG in Pictures/BitSpring Video (Cmd+S, Ctrl+S on Windows, or the
  picture menu), the very picture on screen, at the video's size; HDR is brought down to SDR
  for it, as for the small pictures (`BSV_PICTURES` names another folder)
- Picture by picture while paused: comma goes one back, full stop one on

### Audio controls and playback settings

- Night sound, in the settings: quiet speech raised and loud passages brought down
  (FFmpeg's compand, then a limiter). On ten minutes of an action film the loudness range
  went from 12.8 LU to 5.8 at much the same loudness; the picture still meets its sound
- Clear speech, in the settings: when a track of more channels than the output has (5.1 on
  stereo) is folded down, the centre, where the voices are, goes in at +3 dB instead of −3 and
  the surrounds at −6. Measured on tones: a voice comes out 4.3 dB louder and the surrounds
  4.7 dB quieter than in the usual fold
- Even loudness between files, on unless switched off in the settings: each file is measured
  as broadcasters do (ITU-R BS.1770, from twenty stretches of 15 s across it, as it comes out
  of the player's mix-down), and played louder or quieter as a whole, towards −24 LUFS, by
  at most 9 dB up (and only as far as its loudest sample allows) and 15 down. Its own quiet
  and loud passages stay as mixed. Measuring takes under a second on the SSD and is kept.
  Sampled this way, an episode measured 1.1 dB below a full pass of FFmpeg's ebur128;
  `--loudness <file>` prints what is found
- The files played lately, listed when nothing is open, with where each was stopped; on the
  Mac they are in the Dock's menu as well
- Kept above other windows, or made small in a corner (Cmd+Ctrl+P on the Mac, Ctrl+Shift+P on
  Windows, or the picture menu): above everything, on every desktop and over other programs
  in full screen, drawn by the player itself, HDR included. On Windows that is the system's
  own compact overlay
- Subtitles moved to meet the speech, earlier or later by tenths of a second (up to 30 s
  either way), from the subtitles menu or a key; kept for that file. Subtitles inside the
  video are read ahead by as much as they are moved earlier, so they arrive in time
- Speed from 0.5x to 2x, the sound keeping its pitch (FFmpeg's atempo). The speed stays for
  the next files until the player is closed. Measured with `scripts/sync-check.sh`: the
  picture meets its sound within a few milliseconds at every speed (-12 ms at 0.5x, -3 at 2x,
  against -5 at 1x), with the sound file beside the video as well; 4K Dolby Vision plays at 2x
  with no picture missed
- Settings, each taking effect on the picture as it is changed: the display's peak brightness
  (its own figure, or yours), rendering quality, hardware decoding; subtitle size, subtitle
  brightness in HDR, preferred subtitle and sound languages; picture delay for lip sync
- The picture's brightness, contrast and saturation, in the settings, from −100 to +100 each,
  with a way back to the picture as made; applied by libplacebo as it draws, to SDR and HDR
  alike, at once and while paused

### Upscaling and interpolation

- Upscaling by a small neural network of the player's own, off until switched on in
  settings (on Windows its shaders take twenty seconds to compile the first time, and it has
  not been judged on a real graphics card): a picture
  smaller than the window is doubled before it is fitted there, either as it is or with what
  compression left taken away. The signal panel says when it is at work. The network has the
  size and shape of [ArtCNN](https://github.com/Artoriuz/ArtCNN)'s small one (C4F16: twelve
  thousand numbers, at work on luma alone) and is run as that one is; its weights are ours,
  trained on film where ArtCNN's are trained on drawings (`scripts/upscale-train`: frames of
  Tears of Steel and Sintel and of six clips in the public domain, made smaller twelve ways
  and, for the restoring network, put through x264, x265 and SVT-AV1; four in five of them
  first made softer than their size allows, as a film's picture is that was shot or finished
  smaller than its file). Measured with `scripts/upscale-check.sh`, as PSNR of luma and VMAF
  (an M4 Max, 2026-12-12), on twenty frames of the AOM test clips that had no part in the
  making and were looked at once, when the weights were done: a picture doubled (540p back to
  1080p, as 1080p is on a 4K screen) 39.03 dB and 94.4, against 38.44 and 93.7 with ArtCNN's
  weights and 37.43 and 87.5 for Lanczos; a picture made a third larger (as 1080p is on a
  2560x1440 or a laptop's screen), where the doubled picture is brought down again, 44.57 dB
  and 97.8, against 43.81 and 97.4, and 42.86 and 94.2; a low-bitrate file (x264, crf 30)
  with the restoring network 33.21 dB and 70.5, against 33.06 and 69.6 with ArtCNN's
  restoring weights, and 32.93 and 63.6. Frame by frame ours is ahead of ArtCNN's by both
  measures on all twenty when doubling; a third larger, on all twenty by PSNR and eighteen
  by VMAF; and on nineteen by each in the third case. The
  thirty-eight frames of other films that the making was steered by (what to train on, and
  how crisply the networks draw: one trained to the truth alone is nearer to it by PSNR and
  lower by VMAF than ArtCNN's) say the same: doubled, 40.64 dB and 96.2 against 40.01 and
  95.3; a third larger, 45.81 dB and 98.5 against 45.25 and 98.0; the low-bitrate file,
  34.11 dB and 71.5 against 33.89 and 70.4. The weights of the day before, trained on
  pictures sharp to the pixel alone, were ahead on twenty of those frames and, on eighteen
  fetched afterwards, behind ArtCNN's by half a decibel where the picture is a third larger
  and by 1 to 4 dB on three frames: soft pictures full of texture (aspen leaves, grass in
  the wind), into which a network draws detail finer than they have. The time is that of
  ArtCNN's small
  network, whichever the weights: 7.2 ms a picture from 1080p to 4K, 7.9 ms to 2560x1440.
  What the network doubled is brought down with Lanczos, unless `--render` names another
  filter: the renderer's soft one for making pictures smaller gave VMAF 93.4 on the twenty
  frames, less than no network at all. And it is brought down on the values the file holds,
  not in linear light as the renderer otherwise makes a picture smaller (`--render
  disable_linear_scaling=no` keeps that): a file's picture
  was made from its master on those values, the network is taught to give them back, and
  what it draws at the size of a pixel comes out wrong when averaged as light. In linear
  light (as it was until 2026-12-12) the twenty frames gave 44.14 dB and 98.1, the
  thirty-eight 45.19 and 98.6, and on soft pictures full of texture either network fell
  behind Lanczos alone (the grass in the wind: 39.88 dB against 43.25, and 46.86 now).
  Twenty of the thirty-eight as HDR10 (10 bits, PQ, made from the SDR ones) gain what SDR
  does when doubled, 42.39 dB against 42.09 with ArtCNN's weights and 41.46 for Lanczos, and
  were where linear light cost most: a third larger, 47.18 dB and VMAF 98.3 against 46.94
  and 97.7 with ArtCNN's and 46.46 and 95.3 for Lanczos, where in linear light ours gave
  43.80 and 95.6. Played on the Mac in SDR at 540p and 1080p; HDR10 was played with ArtCNN's
  weights, not yet with ours. Shaders of one's own in a folder `upscaler` beside the settings
  (`Film_C4F16.glsl`, `Film_C4F16_Restoring.glsl`) are taken in place of the two built in:
  the same scripts can be run on films one has, and what comes of that is one's own to use
  and not ours to hand out. Tried on 2026-12-12 with fifteen films and series, it gave 0.06 dB
  on frames of two films kept back, which is nothing: a network this small is held by its size
  and not by what it was shown. A
  graphics card that does not keep up with the network (refreshes missed three seconds on
  end) goes on without it for that video, and the panel says so; if that proves no smoother,
  the network was not what held it up, and comes back. ArtCNN's small network was chosen
  on 2026-12-11 against some twenty other ways (ArtCNN's larger and newer ones, CuNNy, Anime4K,
  RAVU, the Mac's own scaler in VideoToolbox): none gave a better picture for its time on
  film, and those four to six times heavier gave the same one
- Smooth movement, off until switched on in settings (the Mac, macOS 15.4 or later, and
  [Windows](#smooth-movement-on-windows)): every
  refresh of the display that falls between two of the film's pictures shows the picture of
  its own moment, so a film at 24 a second moves as evenly as a display at 60 or 120 allows,
  as a television's motion smoothing does. The movement from each picture to the next is
  found once (by VideoToolbox, on a small copy, 12 ms on an M4 Max) and travels with the
  picture; the renderer draws from it on the picture's own planes, so any size and depth
  goes, 4K and HDR too, at up to 60 pictures a second. No frame is added to the video's own:
  a pair that carries no movement (a cut, movement beyond following) is shown as it is.
  Where the graphics card has no time for a picture at every refresh, the upscaling network
  is given up first, then one is drawn at every second or third refresh, and none once that
  is no longer worth it; only then is the quality lowered. A film that stands shows a
  picture of its own. `scripts/motion-check.sh` measures it against a film's own pictures:
  on Tears of Steel at 1920x800 with every second picture left out, 33.6 dB of brightness
  against the truth where the picture before held gives 25.8 and the two neighbours mixed
  28.5
- Frames in between, the two earlier ways of the same setting: a video at up to 30 pictures
  a second gets one made between every two (25 become 50). Two ways to choose from: the system's
  (VideoToolbox, the Mac only; 8-bit pictures up to 1920x1080, about 15 ms each), and a
  neural network (RIFE through ncnn; 8-bit pictures of any size, heavier: 17 ms at 960x540
  and 51 ms at 1920x1080 on an M4 Max). Nothing is made across a cut, and it is given up for
  a video the machine cannot make them in time for. The signal panel says which

### Chapters, episodes and playlists

- Pause, seeking, volume, full screen; the display and the machine stay awake while a film
  plays, and are let go on pause
- Chapters: the seek bar is cut where each begins, the bubble over it names the chapter under
  the pointer, a menu lists them with their times, and a key goes to the next or the previous.
  A file that marks only its credits gets the film before them as a first, nameless chapter.
  Tried on Blu-ray rips (Avant Title, Opening, A Part ...) and streaming-service files (Recap,
  Intro, End Credits)
- Openings and credits of a series: a button over the picture skips them ("Next episode"
  when nothing follows the credits), or, if chosen in the settings, they are skipped as they
  begin, with a way back. They are found by the chapters' names (Opening, OP, Intro, Ending,
  ED, Credits, and the Russian and Japanese words for them), and otherwise by the sound: the
  start and the end of an episode (about ten minutes and eight) are listened to without the
  picture and compared with the episodes beside it in the folder, as a fingerprint of 32 bits
  every 46 ms (Haitsma and Kalker's). What two episodes share for 15 s to 3.5 min at the
  start is the opening, and up to 15 min at the end the credits. Each file is listened to
  once, in a few seconds, and kept as about 100 KB among the caches. Tried on The Day of the
  Jackal (openings found by sound, 1:15 to 2:16), Cyberpunk Edgerunners 2 (4K, chapters and
  sound agree on the opening) and The Promised Neverland (both by sound). A film alone, or a
  series whose opening sounds different in every episode, gets no button
- The system's media keys: the play key, the next and previous track keys, headphone taps and
  the system's own media controls (Control Center on the Mac, the media overlay on Windows),
  which also show what is playing and its chapter. In a film a track is a chapter: "next"
  goes to the next chapter and, after the last, to the next episode; "previous" goes back to
  the start of the chapter, or to the one before when it has only just begun. The keys
  themselves have not been pressed in a test yet, on either system; what they do has been
  tried through the commands they send
- A film is picked up where it was left, with the sound and subtitle tracks chosen for it; a
  note offers its beginning instead. A film watched to its credits starts from the beginning
- Series: opening one video gathers the other videos of its folder around it, in the order a
  person reads their names (2 before 10). The next and the previous are a key away, and when
  an episode ends the next one starts by itself: where the next file's name continues this
  one's (the two differ in a number), not where two films merely share a folder
- Playlists: a folder opened whole, several files opened together, or an `.m3u8` file. Files
  opened or added together go in the order of their names, as a folder's do (the system hands
  them over in the order they were picked); a playlist keeps its own order. A list can be
  added to, put in order and saved; it plays through, and is picked up on the file it was
  left on
- A sleep timer, from the moon on the transport bar: a pause when the file playing ends (the
  next does not start by itself) or in 15, 30, 60 or 90 minutes, the sound fading out over
  the last 20 seconds; the minutes left stand beside the moon. It pauses rather than closes
- The list of what plays next shows what has been watched: a tick after a file watched to its
  credits, a line under one under way as long as the share of it seen
- A native interface in the system's Liquid Glass (macOS 26 or later): open or drop a file,
  transport, and a signal panel that shows the video's range of light against the display's

## Local files

Desktop playback defaults to local files. A video is never allowed to send the player to the network
or to other files, whatever it claims to be. A playlist is read by the player itself, as a list
of paths on this machine: an address of anything else in it, or a path to another machine
(`\\server\films`, a folder that mounts one when asked, a link that leads to either), is passed
over without being looked for.

The Mac App Store build disables loopback playback. The standard desktop build also accepts
a video that another program on this machine is still
downloading, at the address it serves it from (`http://127.0.0.1:<port>/...`, as BitSpring
Torrent gives for any file of a torrent). The address has to come from the person, on the
command line; one found in a playlist or inside a file is passed over like any other. Only
`http` on `127.0.0.1`, `localhost` or `[::1]` is taken, and what is served there can lead the
player nowhere else: not to another address, not through a proxy, not by being a list of
other files. Seeking goes wherever the download can be sent; where the data has not arrived
yet the picture waits and says so, and goes on by itself. The film is picked up where it was
left the next time, known by the torrent it is from and its place in it. There is no folder
around an address, so no other videos are gathered and no subtitle or sound files are looked
for (one opened or dropped by hand is shown all the same); the small pictures over the seek
bar and saved frames are for files only.

## Windows

On Windows the same player runs through Direct3D 11, inside a native application (WinUI 3)
with the same controls, panels and settings. It builds, plays and draws its interface on the
build machine, which has neither a graphics card nor an HDR screen: HDR output, hardware
decoding and sound on Windows have not yet been judged on a real machine. It has no installer:
each time it starts it tells Windows, for the person using it only, which files it opens and
where it is now.

It has since been run on a machine with an RTX 5080 and an HDR10 display (December 2026):
hardware decoding, HDR output, frames in between by the neural network. Sound has still not
been judged there. A picture decoded by the graphics card stays in its memory all the way to
the screen; `BSV_COPY_PICTURES=1` brings back the way through the computer's own, to compare.

### RTX Video

Where NVIDIA's driver has them, two more choices appear in the settings, both off until
chosen: upscaling by RTX Video Super Resolution (`set upscaling rtx`), which enlarges a
picture to the window and cleans up what compression left, and SDR made HDR by RTX Video HDR
(`set autoHdr rtx`), on a display that is in HDR. They are reached through Direct3D's video
processor, as Chromium and mpv do it, without NVIDIA's closed SDK. On the RTX 5080 a 540p
picture is enlarged to 4K in about half a millisecond.

The driver gives them to one video at a time, of all the programs there are, and says nothing
when it does not: it takes the request and leaves the picture as it was. So the player
compares, every two seconds, a few rows of the picture with and without. While they are the
same it shows its own (the usual scaling; highlights raised as in "standard"), the signal
panel says so, and RTX is taken up again when it works. Neither is used for Dolby Vision's own
colours, for a picture with film grain to add, or for interlaced video, and SDR in BT.2020 is
not made HDR.

### Smooth movement on Windows

The movement is found there by RIFE, the neural network that makes whole frames in between on
the Mac, on a copy of each picture at 960x544; the renderer then draws from it as on the Mac,
at every refresh of the display, on a picture of any size and depth
(`crates/engine/c/motion_rife.c`). Whole frames are not made on Windows: at 3840x2160 an RTX
5080 did not make them in time, and only 8-bit pictures could be given to the network. Finding
the movement takes 15 to 24 ms there with the display at 240 Hz, so videos at up to 30 pictures
a second get it. With RTX Video on, the driver works on the film's own pictures, and those in
between are drawn from what it made.

Measured on 2026-12-30 as `scripts/motion-check.sh` does it, on five stretches of two films at
1920x1080 and 1920x800 with every second picture left out: 33.9 to 46.9 dB of brightness
against the truth, where the picture before held gives 25.6 to 41.1 and the two neighbours
mixed 27.9 to 45.9.

## Android TV

On Android TV the player is at its beginning. The same core runs inside a native application
(`android/`), and the picture takes another road than on the other systems: the device's own
decoder (MediaCodec) draws it straight to the screen, with nothing of ours in between. That is
the only way a television goes into its Dolby Vision mode, since the decoder that does it
belongs to the device and wants the stream whole; a Dolby Vision file is given to it as such
when the device has the decoder and the display takes it, and as the layer underneath (HDR10,
for most) otherwise. The price is everything libplacebo does elsewhere: there is no upscaling,
no frames in between, no picture controls and no tone mapping of our own on this road.
FFmpeg still reads the file, so Matroska carries Dolby Vision here as it does on the Mac.
Subtitles are drawn by the same libass code into a see-through window above the picture.
A decoder of the device's that takes packets and gives no picture, or fails before its
first, is replaced by the system's software one, from the same packets. It counts as giving
none when three seconds after its first packet it has still shown nothing and has either
taken twenty-four packets or refused, for those three seconds, to take another (the player
never has more than a few waiting, so a decoder that stops taking them is never offered
twenty-four). A picture filmed lying on its side, as by a telephone held upright, is stood
up by the device as it shows it; the frames made for the lists are not turned yet, and
such a film's SDR is not raised to HDR, since that drawing would show it lying.

libass finds no fonts by itself on Android, so the player finds them for it
(`crates/engine/c/bsv_android_fonts.inc`). Roboto draws every letter it has. For any other
letter (Japanese, Chinese, Korean, Arabic, Hebrew, Thai, Hindi and the rest, and signs such as
♪) the system is asked which of its fonts it would write that letter in (`AFontMatcher`, from
Android 10 on). On Android 9, where it cannot be asked, the fonts are looked through in the
order of its own list, `/system/etc/fonts.xml`; later systems say of that file that programs
should not read it. Fonts inside a film go before all of these. The letters Chinese, Japanese
and Korean share are drawn as the track's language draws them: by its code, by its title where
Chinese does not say which of its two scripts it is in ("Traditional", 繁體), and with neither,
by kana or hangul in its lines; Chinese that says nothing is drawn as the system does first,
which is simplified. An empty box still stands for emoji, which are coloured pictures and not
outlines; for a letter that none of the television's fonts has (a maker may leave some out);
and where one style of a film would take more than ten fonts, which is libass's own limit.
A font's file is mapped and not read, so the 32 MB of Chinese, Japanese and Korean are not
taken up. In the emulator (64-bit, API 36) a film took 97 MB with a Russian track before this
and after it, and 101 MB instead of 97 with two lines of Japanese; after 2100 different
characters it took 148 MB, 18 of them pages of the font's file that the system can take
back, where Russian lines of the same number took 106. What libass keeps of what it has
drawn is held to 32 MB for each of the two tracks (it would go up to 192).

Sound there goes out through the system's own AudioTrack, two ways. Decoded by FFmpeg, as on
the other systems, with everything the player does to sound (evening out, night sound, clear
speech, speed): in two channels through a television's speakers, in as many as a receiver on
HDMI says it takes. Or handed on undecoded, exactly as it lies in the file, for the
television or the receiver to decode: Dolby Digital and Dolby Digital Plus, when what is
connected says it takes them and the track has more than two channels or carries Dolby Atmos.
That is the only way Atmos is kept, since its objects travel inside Dolby Digital Plus and
nobody but a licensed decoder unpacks them. A stream handed on is not the player's to change:
it is not evened out, not made quieter (the television's own volume does that), and at
another speed or with night sound it is decoded here instead. The setting is on unless
switched off (`set soundPassOn 0`), and the log says which way the sound went (`Sound:`).
Dolby TrueHD and DTS are decoded here: their channels are kept, TrueHD's Atmos is not.

Its interface is the player's own, drawn in Compose for a remote: no ready-made television
components. Where a film is chosen there are no posters: the player looks at nothing but
the person's own files, so a film is shown by a frame out of itself. The first screen shows
large the film the remote is on: a frame of it in the corner, fading into the ground, and
beside it the film's name, how far it was watched and how much of it is left. Under that come
the films left unfinished, each by the frame it was stopped at, and under them the places
films are kept (the device's storage, a USB drive, the person's computers), and after the
places a word, About the player: the version, where the source is, and the licences of
everything the application is made with, which the remote's up and down page through. Inside a
place the folders and films are laid out one of three ways, chosen at the top right and
remembered: as tiles, as a list, or as names beside one large frame with what the film is.
A folder is a stack of frames, its first film's on top. Under a film it says how large the
picture is, how long the film, and its range of light in the colour the line of time will
have when it plays: brass where the television takes that kind, violet where it does not. In a
series' folder what the names share is said once, in the heading, and each episode goes by
what tells it apart; what a release adds to a name about how it was made is left out, the
file itself being asked. A frame of a film on the television is made by the core there (in
software, about a second for a 4K one on the Shield), one from a computer is made by the
computer and sent; both are kept for a month. Over a film there is nothing
until a key is pressed; then the name, the line of time and a row of words to press (sound,
subtitles, chapters, speed, the list of episodes, the signal, settings), each opening a panel
at the right. What the remote is on is porcelain all through, its words in slate, so that
colour is left for the one thing it means here as elsewhere: the line of time is brass while
the picture reaches the screen as made and violet while it is changed on the way, and the
signal panel says the same of the picture and of the sound, with the picture's range of light
drawn against the television's. As on the Mac, a picture handed to the television as it is
counts as made, also when it is brighter than the television says it gets: bringing the
highlights down is then the television's own doing (the signal panel's ruler shows that part
of the range in violet, and says so in words). Violet is for what the device has to convert
first: an HDR picture for a television that takes none, a Dolby Vision one that can only be
shown as the plain HDR underneath. With the bar away, left and right move through the film and
the middle key pauses; the button that skips an opening or the credits takes the middle key
while it shows. The words under the line of time each say beside them what they are set to
(the sound's language, the speed) when there is room for all of that, and stand alone when
there is not. One press of back is one step: out of a panel into the one it was opened from,
then the bar away, then out of the film.

Settings lead to two further panels. The sleep timer pauses after the film playing or in 15,
30, 60 or 90 minutes, and the heading over the film says which while it runs. The picture's
panel sets its shape (as made, 16:9, 4:3, 2.39:1, 1.85:1), cuts away bars that are inside the
picture, and fills the screen with what is left. The device draws the picture, not the
player, so all three are done by where the picture's window is laid: it is made larger than
the screen, and centred, wherever part of the picture is to fall outside it. What is cut
away and still lies on the screen is covered in black by the window the subtitles are drawn
in, under them, so that lines put into the bars are still read; and subtitles are placed by
the part that is seen, their letters as wide as that part makes them and not squeezed to
the whole picture's shape. The subtitles' panel offers a second track, drawn at the top. When a film is picked up where it was left, or an opening was skipped by itself, a
note at the lower left says so for ten seconds, with a word beside it that undoes it ("From
the start", "Watch it"); up on the remote reaches the word, and the middle key stays with
pausing, so a film is not sent to its beginning by the key pressed to pause it. A note or
the skip button coming or going does not move the remote from where the person put it. The
screen is kept awake while a film plays and no longer: paused, ended, or stopped by the sleep
timer, it is the system's to darken, and a film whose screen went comes back at the very
place it was, paused if it was; one that had ended is not opened again. English and
Russian, by the system's language.

A film can be handed over by another application ("open with" in a file manager), as a
`file:` address or as the `content:` one most of them give. Such an address names no file,
and the player plays files, a film's folder being where its other episodes and its subtitles
are found. So the file behind the address is looked for three ways (what the system's files
application writes into the address, what the list of media answers, and the name the system
itself keeps for the file once the address is opened), and whatever comes of that is taken
only as a hint: the film played is a file that is there and can be read, under the storage
films are kept in, never under an application's own folders, and as large as the one the
address opens (an address that cannot be opened is taken only by the path written in it).
The other application is asked apart from the thread the interface is drawn on, so one
slow to answer does not hold the player up, and its answer is dropped if another film was
asked for meanwhile, there or here. A film with no such file behind it (kept in another
application's own storage, or brought from a network by a file manager) is not played, and
the person is told why: where films are chosen, or over the film that is playing. Reading through the address alone was tried and left out:
the system refuses a file opened that way to be opened again by its number, and the core
opens a film more than once.

While a film plays the television is asked to refresh in step with it: for a film of 23.976
pictures a second, a mode of the same size at 23.976 Hz (or a whole multiple), and the
system's own again afterwards. The screen goes dark for a moment as it changes over, and the
sound output is opened again once it has. A film opened over another keeps the mode until
it has said its own rate, so the mode changes once, or not at all between two films of the
same rate.

On an Nvidia Shield TV Pro (2019, Android 11) into a television that takes Dolby Vision, a
Dolby Vision profile 8.1 file in Matroska (4K HEVC, 5.1 Dolby Digital Plus) was played, and
the Shield's own account of itself read while it did: the decoder was `OMX.Nvidia.DOVI.decode`,
the HDMI output was in a Dolby Vision mode (`3840 x 2160 @ 23.976 Hz, YUV422/12/Rec.2020/hdr/DV`),
and the sound left as a direct, non-audio stream in `AUDIO_FORMAT_E_AC3`: handed on undecoded.
Seeking, pause and subtitles worked there in that state, the position keeping time with the
clock. The person watching found it good: the picture, the sound and the two together. A stream with
Dolby Atmos has not been tried: the file had none.

What has been seen to work in the Android TV emulator: H.264 and 8-bit HEVC
playing in time with the clock, pause, seeking with the remote's keys, text subtitles in
Russian, English, Japanese, Chinese of both kinds, Korean, Arabic, Hebrew, Thai and Hindi, with
the fonts found both ways (Android 9 itself, a 32-bit system and a real television's fonts
have not been tried), a film picked up where it was left, the next file starting when one ends, the
loudness measured, and decoded sound through AudioTrack with the clock read from it. The
emulator takes no stream undecoded, so of that road only the refusal has been seen: offered
5.1 Dolby Digital Plus it said no, and the sound was decoded and folded down to two channels.
The interface was driven there with the remote's keys from end to end: both lists, a film
opened from a folder, every panel, a setting stepped, the skip button, back to the lists.
Seen there since: the sleep timer pausing a film a minute after it was set, one run out with
no film open leaving the next film alone, "after this one" keeping the next episode from
starting where the credits would have been skipped into it, and the screen held awake only
while the film played; a paused film still paused after the screen was taken away and given
back at the same second, twice over; a picture cut narrower than the screen with its sides
covered, and one cut to 2.39:1 with its subtitles in the bar over the cover, their letters
of the same shape as with nothing cut; two subtitle tracks at once, one at each edge; each
shape, cut and fill of the picture, read from the bounds of the window it was drawn in; a
clip marked as filmed on its side standing upright in a window of its own shape; the note
of a film picked up, and its word taking the film to its start; a film handed over by
address in each of the three ways, and one with no file behind it refused in words; the
emulator's own H.264 decoder, which takes packets and gives no picture, replaced by the
software one after three seconds; and the build that is given out (made smaller by R8)
playing with sound through every panel.
Not yet built: pictures decoded in software, TrueHD and DTS handed on, a film read through
a `content:` address with no file behind it. Not yet seen on a real device: anything in the
paragraph above, plain HDR10, Dolby Vision profiles 5 and 7, a stream with Atmos, a
television's own Android (only a box into a television so far). The emulator's decoders
take neither 10-bit video nor HDR.

## Films from the computer, on the television

The player on a computer can serve folders of films to the player on a television, over the
home network:

```
bitspring-video --share ~/Movies --share /Volumes/Films
```

The television finds the computer by itself (it asks the network who is there) and lists it
under "Where your films are". The first time, it asks to be let in: the television shows a code of
four figures, the computer shows the television's name and the code it claims, and the person
at the computer says yes or no. From then on the television lists those folders and plays
what is in them, any part of a film in any order, and a film left unfinished is among the
ones to continue.

What is served and to whom is kept narrow. Only the folders named; only videos and the
subtitle and sound files that go with them; nothing is written; a path is followed to where
it really leads before anything is read, so a link inside a folder leads nowhere outside it.
Only addresses of a private network are answered at all, a request has ten seconds to
arrive whole, and one address is served a few connections at a time, so nothing on the
network can hold the computer's player busy by asking slowly or often.

When a television is let in it is given a key, once, and the key is never sent again by
either side. Each time the television comes to the computer it sends a number made up on the
spot; the computer answers with a number of its own and a proof that only the holder of the
key can make, made over both numbers and the address the television came to. The television
checks the proof before it asks for anything, so a device that answers the search under the
computer's name learns nothing and is shown as not being that computer. From the same
numbers both sides work out a pass, which is what the folders and films are asked by: it
lasts twelve hours, not past the computer's player being closed, and is good only from the
television's own address. A television's name on the network can be read by anyone there,
and proofs asked for in it; that costs the television nothing, since asking again replaces
only the passes of the same television at the same address, and when too many are kept the
ones nothing was ever asked by go first. On its side the television connects only to a
numbered address of a private network that the person chose in its interface: nothing in a
file or a playlist can send it there. A film to continue is remembered by its computer and
its path, and is opened again only where that computer answers and proves itself now; where
it once was is not asked, and if the computer is away the television says so. The network's own traffic is not encrypted, so this is for a home network
and the people on it, not for anything wider: someone listening on it sees which films are
watched, could see the key at the moment a television is let in, and could use a pass
while it lasts by taking the television's address.

For the television's tiles the computer also says what a film is (its length, its picture's
size and range of light) and sends one frame of it, at a time asked for or where a frame is
usually taken: made once, a fifth of a second for a 4K film on a Mac, and kept for a month
beside the settings. Only for videos in the shared folders, by the same pass, one film at a
time.

Tried between a Mac and the Shield, over Wi-Fi: the Mac found, the code compared and
accepted, a 4K Dolby Vision episode of 2.3 GB started in a third of a second, in Dolby Vision
with its sound handed on undecoded, a seek from the start to the fifteenth minute playing
again in under two seconds, the film taken up later from where it was left. With the Mac's
player closed and a pretender answering the search under the Mac's name, the television sent
it the one question that asks for a proof, was not given one, and said that the wrong
computer was answering: the key was not sent.

In the Mac and Windows applications this is a lens in the top row of the window, beside the
settings: a television's outline, filled while films are shared, with a play mark while a
television is watching. It opens a panel with one switch, the folders shared (added and
taken away while a film plays: a folder is asked for by a name made from where it is, not
by its place in the list), and the televisions let in, each of which can be forgotten. When
a television asks to be let in the panel opens by itself, whatever the window was showing,
with the television's name, the code it shows set large, and the two answers. Films are
shared for as long as the player is open; while a television reads one, and for ten minutes
after, the computer is kept from going to sleep. The first time, the system may ask whether
the player may be reached on the local network. `--share` on the command line still does
the same without a window, the question answered in the terminal.

Not built yet for films played this way: the next episode by itself and the list of
episodes, subtitle and sound files kept beside the film on the computer, evening out of
loudness and the finding of openings (those listen to the file beforehand). Not built at all
yet: sending a film from the computer to the television, Windows network folders (SMB), DLNA,
WebDAV, NFS. The Windows panel has been built and photographed by the build machine, not
tried by hand, and no television has yet watched films from a Windows computer.

## Dolby Vision on Mac

The RPU is applied by libplacebo (profiles 5 and 8; profile 7 plays its base layer
with the RPU, the enhancement layer is not decoded). The output is HDR10 mapped to the display.
The Mac player does not switch a TV into Dolby Vision mode. Tried on
profile 8.1 (a streaming-service series): it plays with the RPU applied. Profiles 5 and 7 have
not been tried on real files, and the result has not been compared with a licensed device.
A file that is Dolby Vision and HDR10 at once (profile 8.1, and 7) can be played either way:
the signal panel offers the choice, and it is remembered.

## Layout

- `crates/display`: what the display can do (EDID parser, macOS and Windows queries) and the
  policy that picks the output signal. Pure Rust, tested.
- `crates/engine`: decoding (FFmpeg) and rendering (libplacebo over Vulkan; MoltenVK on the Mac).
  A small C bridge in `c/`, a safe Rust API on top. `shaders/film` holds the upscaler's two
  shaders. Their weights are ours, under the player's licence, made by `scripts/upscale-train`
  from frames of Tears of Steel ((CC) Blender Foundation | mango.blender.org) and Sintel
  (© copyright Blender Foundation | durian.blender.org), both under Creative Commons
  Attribution 3.0, and of six clips in the public domain; the network's shape and the
  shaders' code are ArtCNN's (MIT), whose notice each file carries. `shaders/artcnn` holds
  ArtCNN's own two as they are at commit 0837e53, with its licence beside them: the player
  used them until 2026-12-11, and `scripts/upscale-check.sh` holds ours against them. `rife`
  holds the model that makes frames in between and the one layer of it ncnn lacks (MIT).
- `crates/audio`: sound output and the playback clock. On Android that is the system's
  AudioTrack (`src/android.rs`), held for it by the application's `SoundOut`.
- `crates/player`: the window and the playback threads. A library as well as a program, so
  that the Windows application can carry the same player. `queue.rs` is what plays after what
  (folders, playlists), `sidecars.rs` finds the subtitle and sound files that belong to a video.
- `crates/player/macos`: the interface, in SwiftUI. It is compiled into the player and talks to
  it through four C functions (`src/ui.rs`): state goes in as JSON, commands come back as text.
- `crates/winhost`: the player as `bitspring_video_core.dll` for the Windows application. It
  plays into a swapchain that the application shows in one of its panels.
- `crates/androidhost`: the player as `libbitspring_video_core.so` for the Android TV
  application, called through JNI. It plays into two windows of the application's: the
  decoder's, and a see-through one above it for subtitles. `crates/engine/c/bsv_android.inc`
  is the engine's part for that system: the device's decoder and the two windows;
  `bsv_android_fonts.inc` beside it is the fonts for the subtitles.
- `android/`: the Android TV application, in Kotlin, its interface in Compose (`Home.kt`
  and `Shelf.kt` where a film is chosen, `Looks.kt` for the frames shown there, `Player.kt`,
  `Sheets.kt`; colours and the way a thing looks under the remote in `Theme.kt`).
  It talks to the core as the others do: state as JSON, commands as text.
- `windows/BitSpringVideo`: the Windows application, in C# and WinUI 3. It talks to the core
  the way the Mac's interface does: state as JSON, commands as text.
- `crates/player/src/share.rs`: the films of this computer served to a television, and the
  letting in of televisions. `sharing.rs` runs it for a window's interface (the switch, the
  folders, a television's question and its answer); `glance.rs` looks at a film apart from
  playing it, for the frames a television shows. `crates/engine/src/home.rs` is the check a
  television's side makes on an address before it connects.
- `scripts/`: builds the application bundle and gathers its libraries; `sync-check.sh` records
  the player's window with its sound and measures how far a flash is from its beep;
  `upscale-check.sh` measures what the upscaling network gives over the renderer's filters
  and over ArtCNN's weights, and `upscale-train/` is what trained it, with a README of its own.
  `scripts/android/` builds the libraries, the core and the application for Android.
- `assets/icon/`: the app's icon and the script that draws it; and the script that draws the
  pictures for video files and playlists, one for each format with the format's name on it. A file wears one
  where this player is the one chosen to open it: the player offers itself for video files on
  both systems, and never takes a file type from the player already chosen.
- `testdata/make-clips.sh`: generates test clips: grey patches at known luminance, and a flash
  with a beep every second for checking that picture and sound coincide.

## Building (Mac)

```
brew install ffmpeg dav1d libplacebo libass molten-vk vulkan-loader pkgconf ncnn
cargo build --release
```

ncnn is for the neural network that makes frames in between. Without it the player builds
and runs just the same, less that one choice in its settings.

To build the application itself, with its icon, its libraries inside and video files offered
in Finder's "Open With":

```
scripts/bundle-macos.sh        # makes target/bundle/BitSpring Video.app
```

Homebrew's libraries are for your own machine: its FFmpeg includes GPL parts (x264, x265
and other encoders), and its bottles are built for the macOS it runs on, newer than the one
the app asks for. The app to give to others is built with libraries of our own, from each
project's source archive, for Apple silicon and macOS 26: FFmpeg with LGPL parts only,
decoders only (and PNG, for saving a frame), with dav1d for AV1, VideoToolbox, and no TLS,
since the player opens files and plain http on this machine alone; libplacebo with glslang,
Little CMS and the Vulkan loader; libass with FreeType, FriBidi and HarfBuzz; and ncnn.
MoltenVK alone stays Homebrew's, whose bottle is built for macOS 12:

```
scripts/build-libraries-macos.sh   # into target/macos-libs/prefix ($BSV_MAC_LIBS_HOME)
scripts/bundle-macos.sh            # takes them from there by itself, or from $BSV_MAC_LIBS
```

The build needs no more than Xcode's command line tools and Homebrew's pkgconf, python (3.10
or later) and molten-vk; meson, ninja and cmake are fetched from PyPI into
`target/macos-libs/tools`. `cargo build` takes the
libraries when told where they are, `BSV_MAC_LIBS=$PWD/target/macos-libs/prefix cargo build
--release`, and Homebrew's otherwise. The bundle script stops if the player was linked with
any library from elsewhere, if the bundled FFmpeg says it is not under the LGPL, and writes
the licence of every library in it into `Contents/Resources/Licenses.txt`, with where each
one's source is (and how FFmpeg was configured), under what the repository's `NOTICE` says
of the player itself and above the text of the GNU General Public License, version 3, which
the player is under. The LGPL asks for the libraries' source to go with every copy given
out, and the GPL for the player's own: `scripts/build-libraries-macos.sh --sources
<file.tar>` packs the archives, the scripts that built them and the player's source as of
the commit into one file, to be published beside each release.
The app is signed without a certificate, which macOS accepts on the Mac that built it.

The copy for other people's Macs is made by `scripts/release-macos.sh`: the same app signed
with a Developer ID under the hardened runtime, in a disk image, both notarized by Apple,
with the libraries' source, the debug symbols and the checksums beside it in
`target/release-macos`. It needs a "Developer ID Application" certificate in the keychain
and notarization credentials stored as `bitspring-notary`; `--test` makes the same image
signed for this Mac only. It publishes nothing.

## Building (Windows)

Two halves that end up in one folder. The player's core, in an [MSYS2](https://www.msys2.org)
UCRT64 shell:

```
pacman -S mingw-w64-ucrt-x86_64-{rust,gcc,pkgconf,ffmpeg,libplacebo,libass,ntldd}
cargo build --release -p bitspring-video -p bsv-winhost
scripts/package-windows.sh     # the core and its libraries, in target/bundle
```

For frames in between by the neural network the core also needs ncnn, which MSYS2 does not
package: `.github/workflows/windows.yml` shows how it is built and put under `/ucrt64`
beforehand. Without it the core builds and runs without that choice.

And the application, with the [.NET 10 SDK](https://dotnet.microsoft.com/download):

```
dotnet build windows/BitSpringVideo/BitSpringVideo.csproj -c Release -p:Platform=x64
```

That leaves the application in `windows/BitSpringVideo/bin/x64/Release/net10.0-windows10.0.19041.0/win-x64`.
Copy the contents of `target/bundle/BitSpring-Video-windows` into it: `BitSpringVideo.exe` there
is the player. Beside it, `bitspring-video.exe` is the same player in a bare window, for
`--displays`, `--info` and scripted runs. (Do not send the build elsewhere with `-o`: some
versions of the SDK then lose the windows' compiled markup, and the application stops at start.)

MSYS2's libraries are for your own machine: its FFmpeg includes GPL parts (x264, x265 and
other encoders), and it brings about a hundred libraries the player has no use for. The player
to give to others is made, as on the Mac, with libraries of our own, from each project's source
archive (see [Building (Mac)](#building-mac) for what is left out of FFmpeg and why):

```
pacman -S --needed make diffutils mingw-w64-ucrt-x86_64-{gcc,cmake,ninja,pkgconf,nasm,meson,python-jinja}
scripts/build-libraries-windows.sh       # into target/windows-libs/prefix ($BSV_WINDOWS_LIBS_HOME)
scripts/release-windows.sh --sources     # into target/release-windows
```

The second script builds both halves of the player and puts them in one folder with
`Licenses.txt`: the licence of every library and Rust crate in it and of Microsoft's
components, with where each one's source is. It stops at a file it cannot account for, at a
library that is not one of those built, and at an FFmpeg that says it is not under the LGPL.
It leaves the folder, the same as a zip and, with `--sources`, one file with the source of all
of it, the player's own as it is in the working tree included: the LGPL and the GPL ask for it
to be published beside each copy given out. `$DOTNET` names `dotnet.exe` where it is not on
the PATH. The player is not signed, so Windows warns of an unknown publisher, and there is no
installer. `cargo build` takes these libraries when told where they are,
`BSV_WINDOWS_LIBS="$(cygpath -m "$PWD")/target/windows-libs/prefix"`, and MSYS2's otherwise.

`.github/workflows/windows.yml` builds the player with MSYS2's libraries on matching pushes to
main, starts the application on a clip, photographs it, and keeps the folder as a download, to
try and not to hand on.

## Building (Android TV)

On a Mac with the Android SDK and NDK (Android Studio installs both) and Rust's Android targets
(`rustup target add aarch64-linux-android armv7-linux-androideabi`):

```
scripts/android/build-libraries.sh   # FFmpeg, libass and what libass needs, once
scripts/android/build-app.sh         # the core, then android/app/build/outputs/apk/debug/app-debug.apk
```

The first downloads the libraries' sources from their own releases, checks each against a
sum written in the script, and builds them as static libraries for 64-bit and 32-bit ARM
(televisions mostly run 32-bit programs). FFmpeg is built without its GPL parts and without
encoders. Everything is kept under `target/android`, or under `$BSV_ANDROID_HOME` when that is
set; the folder can be moved afterwards, or its disk renamed, as the libraries are read as
lying where they are found. The application is built for Android 9 and later.

The second also writes the licences the application shows (`scripts/android/licenses.py`, into
`android/app/src/main/assets/Licenses.txt`, which is not kept in the repository): whose
the player is, that it is under the GNU General Public License, version 3, and the commit of
its source the build was made from, then each library's licence with its version, where its source is and that source's
sum, and how FFmpeg was configured for each processor, then those of the Android libraries and the Rust crates
the application is made with, and last the GPL's own text. The texts are read out of the
very sources the libraries were built from. It stops rather than leave something out: when FFmpeg came out under another
licence than the LGPL 2.1, a library as built is of another version than the script that
builds them names, or the application has come to use a library the script does not know. On the system's own first screen the application is shown by a banner with its name
on it (`android/app/src/main/res/drawable-xhdpi/banner.png`, 320 by 180), as Google Play asks
of a television application.

```
BSV_MARKETING_VERSION=1.2 scripts/android/release.sh   # the build that is given out
scripts/android/release.sh --test                      # the same build, for trying
```

The build that is given out is for both kinds of processor, made smaller (R8 drops what is
not used, keeping by name the two classes the core calls into), under the version named and
a number the system compares builds by (1.2.3 is 10203, or `BSV_ANDROID_VERSION_CODE`). It
comes out of one build in two forms: an `.apk`, which installs on any Android TV as it is,
and an `.aab` (an Android App Bundle), the only form Google Play takes a new application in.
Play makes each device's `.apk` out of the bundle, with the one core that device runs, and
signs those with a key it keeps itself; a second upload under a number it has already seen
is refused, so every bundle sent to it has a number of its own.

Both are signed with a key that is not in the repository: `android/keystore.properties` says
where it lies, and the top of the script says how such a key is made. A build signed with
another key does not install over one already on a device, and Play takes a bundle only
when it is signed with the key the first one was, so the key is made once and kept. The
script refuses a tree with changes that are not committed and a version already built,
checks the `.apk`'s signature, that the bundle holds what was signed and was signed with the
same key, and that both cores and the licences are inside each, and leaves the two files in
`target/release-android` (`BitSpring-Video-<version>-android-tv.apk` and `.aab`) with their
SHA-256. Beside them it leaves `-library-sources.tar`: the libraries' archives, the scripts
that build them and the application's own source as of the commit the release was built at
(`scripts/android/build-libraries.sh --sources <file.tar>`), which the LGPL asks to go with
every copy given out, so it is published where the release is. It is refused when a folder
the libraries were built from no longer holds what its archive does. `--test` asks for none of that, signs with the debugging key when there is no
other, and is not for giving out: Play refuses a bundle signed with that key.

`scripts/android/try.sh <file on the device>` builds, installs on whatever `adb` sees, plays
the file and prints what the player logged (`adb logcat -s BitSpringVideo`).
`adb shell setprop debug.bsv.decoder <name>` has one decoder used for every video, to find
out what a device's decoders do; `adb shell setprop debug.bsv.passthrough force` has a Dolby
stream offered to an output that does not say it takes one; `adb shell setprop debug.bsv.fonts
listed` has the subtitles' fonts found as on Android 9, for an application started afterwards.

## Running

```
bitspring-video                     open the player; drop a video on it
bitspring-video <file>              play; the other videos of its folder follow
bitspring-video <folder>            play the folder's videos, one after another
bitspring-video <a> <b> <list.m3u8> play these in this order
bitspring-video http://127.0.0.1:<port>/<key>/<info hash>/<n>/<name>
                                    play a video BitSpring Torrent is still downloading
bitspring-video --share <folder>    serve the folder's films to a television on the home network
bitspring-video --displays          what each connected display can do
bitspring-video --sound-outputs     the sound outputs there are, and the ids the settings keep
bitspring-video --info <file>       what the file is and how it would be shown
bitspring-video --skips <file>      where its opening and credits are, and how that was found
bitspring-video --loudness <file>   how loud it is, and how much it is made louder or quieter
bitspring-video --hdr passthrough <file>
bitspring-video --audio-delay 80 <file>     the TV or receiver delays sound by 80 ms
```

Keys: Space pauses, Left / Right seek 5 seconds (with Shift, a minute; with Option on the
Mac and Ctrl on Windows, a chapter), Page Down / Page Up go to the next and the previous
chapter, [ and ] change the speed by a quarter (Delete or Backspace for the usual one), Z and X
move the subtitles a tenth of a second earlier or later (with Shift, a second), Up / Down
change the volume, M mutes, S steps through the subtitle tracks, A through the sound tracks, N and P go to
the next and the previous file of the folder or the playlist, L opens the list, F or a
double-click for full screen, I opens the signal panel, Cmd+comma the settings, Cmd+O a file. G skips an opening or the credits, T pauses after the file playing. The controls hide after a few seconds of playback and return when the pointer moves.

Each of these keys can be changed in the settings (the keys group: click the key, press the new
one). A key is known by its place on the keyboard, so the same keys work whatever the keyboard's
language; one key does one thing, so a key given to an action is taken from the one that had it.
Escape, the keys with Command or Ctrl, and Shift's longer step stay as they are.

Colour in the interface means one thing. Brass: the picture reaches the screen as it was
mastered. Violet: it is being changed to fit the display. The signal panel says which, and why.

Settings are kept in `~/Library/Application Support/BitSpring Video/settings.json`
(`--settings <file>` to keep them elsewhere). Options given on the command line hold for that
run and are not saved. Beside the settings, `history.json` holds where each film was stopped
and the tracks chosen for it; a film is known by its size and the beginning of its contents, so
renaming or moving it changes nothing. It also holds which file each playlist, or folder opened
whole, was left on. `--start <seconds>` begins there whatever is remembered.

For testing without a keyboard, `--script "2:pause,4:pause,5:seek+10,9:quit"` runs commands at
given times (`pin` keeps the controls up, `panel` opens the signal panel, `queue` the list;
`next`, `previous`, `play 2`, `add <file>`, `save <list>` work the list; any command the
interface sends, such as `chapter-next` or `skip-previous`, works too), and `--verbose` prints
the playback clock once a second.

### HDR modes

- `auto` / `tonemap` maps the picture to the display range. On macOS, static PQ titles that
  fit the target use their reported peak without re-estimating it per scene. Over-range
  titles and HDR-to-SDR conversion keep the selected preset's peak detection. An explicit
  `--render peak_detect=yes` or `--render peak_detect=no` overrides this choice.
- `passthrough` requests the source HDR range and transfer function. macOS and the display
  still control final presentation.
- `sdr` always requests SDR.

On the Mac, HDR for an external display is switched on in System Settings > Displays.
