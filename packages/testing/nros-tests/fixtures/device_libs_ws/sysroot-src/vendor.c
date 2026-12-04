/* Issue 3030 -- the stand-in vendor library of device_libs_ws's test sysroot:
 * two functions and one data object, as a SoC vendor's media library has.
 * Rebuild `../sysroot/usr/lib/libvendor.so` from this directory with
 *
 *   zig cc -target aarch64-linux-musl -shared -fPIC -O1 -s \
 *       -o ../sysroot/usr/lib/libvendor.so vendor.c
 *
 * (zig 0.17.1, `nros setup --tool zig`). */
#include "../sysroot/usr/include/vendor.h"

int vendor_frames_seen = 0;

int vendor_media_open(int channel) { return channel >= 0 ? 0 : -1; }

int vendor_frame_count(void) { return ++vendor_frames_seen; }
