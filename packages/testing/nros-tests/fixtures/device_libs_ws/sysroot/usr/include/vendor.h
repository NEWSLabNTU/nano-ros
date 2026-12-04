/* Issue 3030 -- the stand-in vendor SDK header of device_libs_ws's test
 * sysroot. It exists only here, as a SoC vendor's does, never on the host. */
#ifndef VENDOR_H
#define VENDOR_H
#ifdef __cplusplus
extern "C" {
#endif

/* Opens a media channel; 0 on success. */
int vendor_media_open(int channel);
/* Frames the channel has delivered. */
int vendor_frame_count(void);
extern int vendor_frames_seen;

#ifdef __cplusplus
}
#endif
#endif
