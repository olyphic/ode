#ifndef _WIN32
#define _POSIX_C_SOURCE 200809L
#endif
#include "decoder.h"
#include <errno.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/channel_layout.h>
#include <libavutil/mem.h>
#include <libavutil/opt.h>
#include <libswresample/swresample.h>
#ifdef _WIN32
#include <windows.h>
#define seek_file _fseeki64
#define tell_file _ftelli64
#else
#define seek_file fseeko
#define tell_file ftello
#endif

enum { RATE = 48000, CHANNELS = 2, MAX_PACKET = 1024 * 1024,
       MAX_INPUT_FRAME = 16384, MAX_OUTPUT_FRAME = 131072 };
#define MAX_DURATION_MS INT64_C(1800000)
#define MAX_TRACK_FRAMES (MAX_DURATION_MS * RATE / 1000)

struct OdeDecoder {
    FILE *file;
    AVIOContext *io;
    AVFormatContext *format;
    AVCodecContext *codec;
    AVPacket *packet;
    AVFrame *frame;
    SwrContext *swr;
    int stream;
    int draining;
    int ended;
    int input_rate;
    enum AVSampleFormat input_format;
    AVChannelLayout input_layout;
    float *converted;
    int converted_len;
    int converted_pos;
    int64_t duration_ms;
    int64_t timeline_frame;
    int64_t seek_target;
    int64_t decoded_work;
    const char *error;
};

static int fail(OdeDecoder *d, const char *message) {
    d->error = message;
    return -1;
}

static int read_input(void *opaque, uint8_t *buffer, int size) {
    OdeDecoder *d = opaque;
    size_t got = fread(buffer, 1, (size_t)size, d->file);
    if (got) return (int)got;
    return ferror(d->file) ? AVERROR(EIO) : AVERROR_EOF;
}

static int64_t seek_input(void *opaque, int64_t offset, int whence) {
    OdeDecoder *d = opaque;
    if (whence == AVSEEK_SIZE) {
        int64_t pos = tell_file(d->file);
        if (pos < 0 || seek_file(d->file, 0, SEEK_END)) return AVERROR(EIO);
        int64_t size = tell_file(d->file);
        if (seek_file(d->file, pos, SEEK_SET)) return AVERROR(EIO);
        return size;
    }
    whence &= ~AVSEEK_FORCE;
    if (whence != SEEK_SET && whence != SEEK_CUR && whence != SEEK_END)
        return AVERROR(EINVAL);
    if (seek_file(d->file, offset, whence)) return AVERROR(EIO);
    return tell_file(d->file);
}

static int valid_audio(int channels, int rate, int samples) {
    return channels > 0 && channels <= 8 && rate >= 8000 && rate <= 192000 &&
           samples >= 0 && samples <= MAX_INPUT_FRAME;
}

int ode_decoder_time_subtract(int64_t a, int64_t b, int64_t *result) {
    if ((b > 0 && a < INT64_MIN + b) || (b < 0 && a > INT64_MAX + b)) return -1;
    *result = a - b;
    return 0;
}

int ode_decoder_time_add(int64_t a, int64_t b, int64_t *result) {
    if ((b > 0 && a > INT64_MAX - b) || (b < 0 && a < INT64_MIN - b)) return -1;
    *result = a + b;
    return 0;
}

int ode_decoder_time_rescale(int64_t value, int from_num, int from_den,
                            int to_num, int to_den, int64_t *result) {
    if (from_num <= 0 || from_den <= 0 || to_num <= 0 || to_den <= 0 ||
            value == AV_NOPTS_VALUE) return -1;
    int64_t scaled = av_rescale_q(value, (AVRational){from_num, from_den},
                                 (AVRational){to_num, to_den});
    if (scaled == INT64_MIN) return -1;
    *result = scaled;
    return 0;
}

static int bounded_buffer(AVCodecContext *context, AVFrame *frame, int flags) {
    if (!valid_audio(frame->ch_layout.nb_channels, frame->sample_rate, frame->nb_samples))
        return AVERROR(EINVAL);
    return avcodec_default_get_buffer2(context, frame, flags);
}

void ode_decoder_close(OdeDecoder *d) {
    if (!d) return;
    swr_free(&d->swr);
    av_channel_layout_uninit(&d->input_layout);
    av_frame_free(&d->frame);
    av_packet_free(&d->packet);
    avcodec_free_context(&d->codec);
    avformat_close_input(&d->format);
    if (d->io) {
        av_freep(&d->io->buffer);
        avio_context_free(&d->io);
    }
    if (d->file) fclose(d->file);
    av_free(d->converted);
    free(d);
}

static FILE *open_input(const char *path) {
#ifdef _WIN32
    int count = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path, -1, NULL, 0);
    if (count <= 0 || count > 32768) return NULL;
    wchar_t *wide = malloc((size_t)count * sizeof(wchar_t));
    if (!wide) return NULL;
    MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path, -1, wide, count);
    FILE *file = _wfopen(wide, L"rb");
    free(wide);
    return file;
#else
    return fopen(path, "rb");
#endif
}

OdeDecoder *ode_decoder_open(const char *path, char *error, int error_len) {
    /* This limits each av_malloc allocation, not the sum of native allocations. */
    av_max_alloc(64 * 1024 * 1024);
    av_log_set_level(AV_LOG_QUIET);
    OdeDecoder *d = calloc(1, sizeof(*d));
    if (!d) return NULL;
    d->duration_ms = -1;
    d->seek_target = -1;
    d->error = "audio decoder initialization failed";
    d->file = open_input(path);
    if (!d->file) goto bad;
    if (seek_file(d->file, 0, SEEK_END)) goto bad;
    int64_t size = tell_file(d->file);
    if (size <= 0 || size > 32 * 1024 * 1024 || seek_file(d->file, 0, SEEK_SET)) {
        d->error = "audio encoded size exceeds limit or is empty";
        goto bad;
    }
    unsigned char *io_buffer = av_malloc(32768);
    if (!io_buffer) goto bad;
    d->io = avio_alloc_context(io_buffer, 32768, 0, d, read_input, NULL, seek_input);
    if (!d->io) { av_free(io_buffer); goto bad; }
    d->format = avformat_alloc_context();
    if (!d->format) goto bad;
    d->format->pb = d->io;
    d->format->flags |= AVFMT_FLAG_CUSTOM_IO;
    d->format->probesize = 1024 * 1024;
    d->format->max_analyze_duration = 5 * AV_TIME_BASE;
    d->format->max_streams = 8;
    AVDictionary *options = NULL;
    av_dict_set(&options, "format_whitelist", "ogg,wav,mp3", 0);
    av_dict_set(&options, "protocol_whitelist", "", 0);
    int opened = avformat_open_input(&d->format, NULL, NULL, &options);
    av_dict_free(&options);
    if (opened < 0 || avformat_find_stream_info(d->format, NULL) < 0) {
        d->error = "unsupported or malformed audio container";
        goto bad;
    }
    const AVCodec *codec = NULL;
    d->stream = av_find_best_stream(d->format, AVMEDIA_TYPE_AUDIO, -1, -1, &codec, 0);
    if (d->stream < 0 || !codec) goto bad;
    switch (codec->id) {
    case AV_CODEC_ID_OPUS: case AV_CODEC_ID_MP3:
    case AV_CODEC_ID_PCM_S16LE: case AV_CODEC_ID_PCM_S24LE:
    case AV_CODEC_ID_PCM_S32LE: case AV_CODEC_ID_PCM_F32LE: break;
    default: d->error = "unsupported audio codec"; goto bad;
    }
    d->codec = avcodec_alloc_context3(codec);
    if (!d->codec || avcodec_parameters_to_context(d->codec,
            d->format->streams[d->stream]->codecpar) < 0) goto bad;
    if (!valid_audio(d->codec->ch_layout.nb_channels, d->codec->sample_rate, 0)) {
        d->error = "audio channels or sample rate exceed limits";
        goto bad;
    }
    d->codec->thread_count = 1;
    d->codec->get_buffer2 = bounded_buffer;
    if (avcodec_open2(d->codec, codec, NULL) < 0) goto bad;
    AVStream *stream = d->format->streams[d->stream];
    if (stream->time_base.num <= 0 || stream->time_base.den <= 0) {
        d->error = "invalid audio time base";
        goto bad;
    }
    if (stream->duration != AV_NOPTS_VALUE) {
        if (ode_decoder_time_rescale(stream->duration, stream->time_base.num,
                stream->time_base.den, 1, 1000, &d->duration_ms)) {
            d->error = "audio duration rescaling overflow";
            goto bad;
        }
    } else if (d->format->duration != AV_NOPTS_VALUE)
        d->duration_ms = d->format->duration / (AV_TIME_BASE / 1000);
    if (d->duration_ms > MAX_DURATION_MS) {
        d->error = "audio duration exceeds 30 minute limit";
        goto bad;
    }
    d->frame = av_frame_alloc();
    d->packet = av_packet_alloc();
    d->converted = av_malloc((size_t)MAX_OUTPUT_FRAME * CHANNELS * sizeof(float));
    if (!d->frame || !d->packet || !d->converted) goto bad;
    return d;
bad:
    if (error && error_len > 0) snprintf(error, (size_t)error_len, "%s", d->error);
    ode_decoder_close(d);
    return NULL;
}

int64_t ode_decoder_duration_ms(const OdeDecoder *d) { return d->duration_ms; }
const char *ode_decoder_error(const OdeDecoder *d) { return d->error; }

static int convert(OdeDecoder *d) {
    AVFrame *frame = d->frame;
    if (!valid_audio(frame->ch_layout.nb_channels, frame->sample_rate, frame->nb_samples))
        return fail(d, "decoded audio frame exceeds limits");
    if (!d->swr) {
        AVChannelLayout stereo = AV_CHANNEL_LAYOUT_STEREO;
        if (swr_alloc_set_opts2(&d->swr, &stereo, AV_SAMPLE_FMT_FLT, RATE,
                &frame->ch_layout, (enum AVSampleFormat)frame->format,
                frame->sample_rate, 0, NULL) < 0 || swr_init(d->swr) < 0)
            return fail(d, "audio resampler initialization failed");
        d->input_rate = frame->sample_rate;
        d->input_format = (enum AVSampleFormat)frame->format;
        if (av_channel_layout_copy(&d->input_layout, &frame->ch_layout) < 0)
            return fail(d, "audio channel layout failed");
    } else if (d->input_rate != frame->sample_rate ||
            d->input_format != (enum AVSampleFormat)frame->format ||
            av_channel_layout_compare(&d->input_layout, &frame->ch_layout))
        return fail(d, "changing audio format is unsupported");
    int maximum = swr_get_out_samples(d->swr, frame->nb_samples);
    if (maximum < 0 || maximum > MAX_OUTPUT_FRAME)
        return fail(d, "resampled audio frame exceeds limits");
    uint8_t *out[] = {(uint8_t *)d->converted};
    int count = swr_convert(d->swr, out, MAX_OUTPUT_FRAME,
        (const uint8_t **)frame->extended_data, frame->nb_samples);
    if (count < 0) return fail(d, "audio resampling failed");
    for (int i = 0; i < count * CHANNELS; ++i)
        if (!isfinite(d->converted[i])) return fail(d, "nonfinite decoded audio sample");
    if (count > MAX_TRACK_FRAMES - d->decoded_work)
        return fail(d, "decoded audio work exceeds limit");
    d->decoded_work += count;
    int64_t frame_start = d->timeline_frame;
    if (frame->best_effort_timestamp != AV_NOPTS_VALUE) {
        AVRational time_base = d->format->streams[d->stream]->time_base;
        if (ode_decoder_time_rescale(frame->best_effort_timestamp,
                time_base.num, time_base.den, 1, RATE, &frame_start))
            return fail(d, "audio timestamp rescaling overflow");
        int64_t start = d->format->streams[d->stream]->start_time;
        if (start != AV_NOPTS_VALUE) {
            int64_t offset;
            if (ode_decoder_time_rescale(start, time_base.num, time_base.den, 1, RATE, &offset) ||
                    ode_decoder_time_subtract(frame_start, offset, &frame_start))
                return fail(d, "audio timestamp offset overflow");
        }
        if (frame_start < 0) frame_start = 0;
    }
    if (frame_start > MAX_TRACK_FRAMES || count > MAX_TRACK_FRAMES - frame_start)
        return fail(d, "decoded audio duration exceeds limit");
    d->timeline_frame = frame_start + count;
    d->converted_pos = 0;
    d->converted_len = count;
    if (d->seek_target >= 0) {
        int64_t skip = d->seek_target - frame_start;
        if (skip > 0) d->converted_pos = skip > count ? count : (int)skip;
        if (d->timeline_frame >= d->seek_target) d->seek_target = -1;
    }
    return 0;
}

int ode_decoder_read(OdeDecoder *d, float *samples, int frames) {
    if (frames <= 0 || frames > MAX_OUTPUT_FRAME) return fail(d, "invalid output request");
    for (;;) {
        int available = d->converted_len - d->converted_pos;
        if (available) {
            int take = available < frames ? available : frames;
            memcpy(samples, d->converted + d->converted_pos * CHANNELS,
                   (size_t)take * CHANNELS * sizeof(float));
            d->converted_pos += take;
            return take;
        }
        if (d->ended) return 0;
        int got = avcodec_receive_frame(d->codec, d->frame);
        if (got == 0) {
            int result = convert(d);
            av_frame_unref(d->frame);
            if (result < 0) return -1;
            continue;
        }
        if (got == AVERROR_EOF) {
            uint8_t *out[] = {(uint8_t *)d->converted};
            int count = d->swr ? swr_convert(d->swr, out, MAX_OUTPUT_FRAME, NULL, 0) : 0;
            if (count < 0) return fail(d, "audio resampler drain failed");
            for (int i = 0; i < count * CHANNELS; ++i)
                if (!isfinite(d->converted[i])) return fail(d, "nonfinite decoded audio sample");
            if (count > MAX_TRACK_FRAMES - d->decoded_work)
                return fail(d, "decoded audio work exceeds limit");
            if (count > MAX_TRACK_FRAMES - d->timeline_frame)
                return fail(d, "decoded audio duration exceeds limit");
            d->decoded_work += count;
            d->timeline_frame += count;
            d->converted_pos = 0;
            d->converted_len = count;
            d->ended = 1;
            continue;
        }
        if (got != AVERROR(EAGAIN)) return fail(d, "audio decode failed");
        if (d->draining) return fail(d, "audio decoder did not drain");
        for (;;) {
            int read = av_read_frame(d->format, d->packet);
            if (read == AVERROR_EOF) {
                d->draining = 1;
                if (avcodec_send_packet(d->codec, NULL) < 0)
                    return fail(d, "audio decoder drain failed");
                break;
            }
            if (read < 0) return fail(d, "audio packet read failed");
            if (d->packet->size > MAX_PACKET) {
                av_packet_unref(d->packet);
                return fail(d, "audio packet exceeds limit");
            }
            if (d->packet->stream_index == d->stream) {
                int sent = avcodec_send_packet(d->codec, d->packet);
                av_packet_unref(d->packet);
                if (sent < 0) return fail(d, "audio packet rejected");
                break;
            }
            av_packet_unref(d->packet);
        }
    }
}

int64_t ode_decoder_seek(OdeDecoder *d, int64_t milliseconds) {
    /* Probed container duration is only a hint: lying granules must not make
     * an otherwise valid seek fail solely because metadata understates it. */
    if (milliseconds < 0 || milliseconds > MAX_DURATION_MS) {
        fail(d, "seek is outside the track");
        return -1;
    }
    AVStream *stream = d->format->streams[d->stream];
    int64_t timestamp;
    if (ode_decoder_time_rescale(milliseconds, 1, 1000, stream->time_base.num,
            stream->time_base.den, &timestamp) || (stream->start_time != AV_NOPTS_VALUE &&
            ode_decoder_time_add(timestamp, stream->start_time, &timestamp))) {
        fail(d, "audio seek timestamp overflow");
        return -1;
    }
    if (av_seek_frame(d->format, d->stream, timestamp, AVSEEK_FLAG_BACKWARD) < 0) {
        fail(d, "audio seek is unsupported");
        return -1;
    }
    avcodec_flush_buffers(d->codec);
    av_frame_unref(d->frame);
    av_packet_unref(d->packet);
    swr_free(&d->swr);
    av_channel_layout_uninit(&d->input_layout);
    d->draining = 0;
    d->ended = 0;
    d->converted_len = 0;
    d->converted_pos = 0;
    d->timeline_frame = milliseconds * RATE / 1000;
    d->seek_target = d->timeline_frame;
    d->decoded_work = 0;
    /* Validate the actual seek result before reporting a new origin. In
     * particular, success from av_seek_frame alone does not establish that
     * the requested position exists. Preserve the first decoded output frame. */
    float first[CHANNELS];
    int read = ode_decoder_read(d, first, 1);
    if (read < 0) return -1;
    if (read == 0) {
        d->seek_target = -1;
        return d->timeline_frame * 1000 / RATE;
    }
    d->converted_pos -= 1;
    int64_t actual_frame = d->timeline_frame - d->converted_len + d->converted_pos;
    return actual_frame * 1000 / RATE;
}
