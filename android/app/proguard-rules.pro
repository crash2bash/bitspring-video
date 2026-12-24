# The core (crates/androidhost, crates/audio) finds these by name from native code: the sound
# output's functions, each looked up once by its name and the kinds of its arguments
# (crates/audio/src/android.rs). Renamed or left out, sound would fail with no word at build time.
-keep class app.bitspring.video.SoundOut { *; }

# The functions the core itself provides are found by the names it gives them
# (Java_app_bitspring_video_Core_...).
-keep class app.bitspring.video.Core { *; }
