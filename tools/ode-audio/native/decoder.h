#ifndef ODE_AUDIO_DECODER_H
#define ODE_AUDIO_DECODER_H
#include <stdint.h>
typedef struct OdeDecoder OdeDecoder;
/* All errors are bounded constant diagnostics, never paths or input bytes. */
OdeDecoder *ode_decoder_open(const char *path, char *error, int error_len);
void ode_decoder_close(OdeDecoder *decoder);
int64_t ode_decoder_duration_ms(const OdeDecoder *decoder);
/* Reads interleaved 48kHz stereo float32. Returns frames, 0 EOF, -1 error. */
int ode_decoder_read(OdeDecoder *decoder, float *samples, int frames);
/* Returns actual seek origin in milliseconds, or -1. */
int64_t ode_decoder_seek(OdeDecoder *decoder, int64_t milliseconds);
const char *ode_decoder_error(const OdeDecoder *decoder);
/* Checked timestamp primitives used by decoding and seeking. Public within the
 * private bridge so native boundary tests exercise the actual arithmetic. */
int ode_decoder_time_subtract(int64_t a, int64_t b, int64_t *result);
int ode_decoder_time_add(int64_t a, int64_t b, int64_t *result);
int ode_decoder_time_rescale(int64_t value, int from_num, int from_den,
                            int to_num, int to_den, int64_t *result);
#endif
