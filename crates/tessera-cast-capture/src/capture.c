/*
 * PipeWire DMA-BUF (VPP) or mapped RGB (swscale) -> NV12 -> h264_vaapi.
 *
 * Exits with:
 *   0  clean shutdown (SIGINT/SIGTERM or stdout closed)
 *   2  DMA-BUF capture/negotiation/VA-API unavailable (caller should fall back to SHM)
 *   1  fatal invocation or runtime error
 */

#define _GNU_SOURCE

#include <errno.h>
#include <endian.h>
#include <inttypes.h>
#include <signal.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

#include <drm_fourcc.h>
#include <libavcodec/avcodec.h>
#include <libswscale/swscale.h>
#include <libavutil/avutil.h>
#include <libavutil/buffer.h>
#include <libavutil/error.h>
#include <libavutil/frame.h>
#include <libavutil/hwcontext.h>
#include <libavutil/hwcontext_vaapi.h>
#include <libavutil/opt.h>
#include <libavutil/pixfmt.h>
#include <pipewire/pipewire.h>
#include <spa/buffer/buffer.h>
#include <spa/param/param.h>
#include <spa/param/video/format-utils.h>
#include <spa/param/video/raw.h>
#include <spa/pod/builder.h>
#include <spa/pod/pod.h>
#include <va/va.h>
#include <va/va_drmcommon.h>
#include <va/va_vpp.h>

#define EXIT_FALLBACK 2

struct capture_state {
    uint32_t node_id;
    uint32_t dst_w;
    uint32_t dst_h;
    uint32_t fps;
    int64_t bitrate;
    int64_t requested_bitrate;
    int profile;
    bool pull;
    bool shm;
    struct SwsContext *scale;
    AVFrame *staging;
    uint32_t stride;
    uint64_t queued_us, import_us, encode_us;
    bool repeated;
    bool vbr;
    const char *vaapi_device;

    struct pw_main_loop *loop;
    struct pw_context *context;
    struct pw_core *core;
    struct pw_stream *stream;
    struct spa_hook core_listener;
    struct spa_hook stream_listener;
    struct spa_source *sigint_src;
    struct spa_source *sigterm_src;
    struct spa_source *frame_timer;
    struct spa_source *requests;
    struct spa_source *timeout_timer;

    /* Negotiated source format */
    bool got_first_frame;
    bool modifier_fixated;
    uint32_t spa_format;
    uint32_t drm_fourcc;
    uint32_t va_fourcc;
    uint32_t src_w;
    uint32_t src_h;
    uint64_t modifier;

    /* VA-API + FFmpeg shared device context */
    AVBufferRef *hw_device_ctx;
    AVBufferRef *hw_frames_ctx;
    VADisplay va_dpy;
    VAConfigID vpp_config;
    VAContextID vpp_ctx;
    AVCodecContext *enc_ctx;
    AVPacket *pkt;
    AVFrame *last_nv12;
    int64_t next_pts;

    /* Latest pending PipeWire buffer (drained on process, converted on timer) */
    struct pw_buffer *pending_buf;
    int exit_code;
    bool quitting;
    uint64_t frames_encoded;
};

static uint32_t va_fourcc_for_spa(uint32_t spa_format) {
    switch (spa_format) {
    case SPA_VIDEO_FORMAT_BGRx: return VA_FOURCC_BGRX;
    case SPA_VIDEO_FORMAT_BGRA: return VA_FOURCC_BGRA;
    case SPA_VIDEO_FORMAT_RGBx: return VA_FOURCC_RGBX;
    case SPA_VIDEO_FORMAT_RGBA: return VA_FOURCC_RGBA;
    case SPA_VIDEO_FORMAT_xBGR: return VA_FOURCC_XBGR;
    case SPA_VIDEO_FORMAT_ABGR: return VA_FOURCC_ABGR;
    case SPA_VIDEO_FORMAT_xRGB: return VA_FOURCC_XRGB;
    case SPA_VIDEO_FORMAT_ARGB: return VA_FOURCC_ARGB;
    default: return 0;
    }
}

static uint32_t drm_fourcc_for_spa(uint32_t spa_format) {
    switch (spa_format) {
    case SPA_VIDEO_FORMAT_BGRx: return DRM_FORMAT_XRGB8888;
    case SPA_VIDEO_FORMAT_BGRA: return DRM_FORMAT_ARGB8888;
    case SPA_VIDEO_FORMAT_RGBx: return DRM_FORMAT_XBGR8888;
    case SPA_VIDEO_FORMAT_RGBA: return DRM_FORMAT_ABGR8888;
    case SPA_VIDEO_FORMAT_xBGR: return DRM_FORMAT_RGBX8888;
    case SPA_VIDEO_FORMAT_ABGR: return DRM_FORMAT_RGBA8888;
    case SPA_VIDEO_FORMAT_xRGB: return DRM_FORMAT_BGRX8888;
    case SPA_VIDEO_FORMAT_ARGB: return DRM_FORMAT_BGRA8888;
    default: return 0;
    }
}

static void request_quit(struct capture_state *st, int code) {
    if (!st->quitting) {
        st->quitting = true;
        st->exit_code = code;
        if (st->loop) {
            pw_main_loop_quit(st->loop);
        }
    }
}

static void release_pending_buffer(struct capture_state *st) {
    if (st->pending_buf && st->stream) {
        pw_stream_queue_buffer(st->stream, st->pending_buf);
    }
    st->pending_buf = NULL;
}

static bool write_all(int fd, const uint8_t *data, size_t len) {
    size_t written = 0;
    while (written < len) {
        ssize_t n = write(fd, data + written, len - written);
        if (n > 0) {
            written += (size_t)n;
        } else if (n < 0 && errno == EINTR) {
            continue;
        } else {
            return false;
        }
    }
    return true;
}

static AVCodecContext *open_encoder(const struct capture_state *st, int64_t bitrate) {
    const AVCodec *codec = avcodec_find_encoder_by_name("h264_vaapi");
    if (!codec) {
        fprintf(stderr, "tessera-cast-capture: h264_vaapi encoder not available\n");
        return NULL;
    }

    AVCodecContext *ctx = avcodec_alloc_context3(codec);
    if (!ctx) {
        fprintf(stderr, "tessera-cast-capture: avcodec_alloc_context3 failed\n");
        return NULL;
    }

    ctx->width = (int)st->dst_w;
    ctx->height = (int)st->dst_h;
    ctx->time_base = (AVRational){1, (int)st->fps};
    ctx->framerate = (AVRational){(int)st->fps, 1};
    ctx->pix_fmt = AV_PIX_FMT_VAAPI;
    ctx->hw_frames_ctx = av_buffer_ref(st->hw_frames_ctx);
    if (!ctx->hw_frames_ctx) {
        avcodec_free_context(&ctx);
        return NULL;
    }
    ctx->profile = st->profile;
    ctx->gop_size = (int)st->fps;
    ctx->max_b_frames = 0;
    /* Keep the peak budget for motion, without padding mostly static
     * desktop frames to the peak and blocking the PipeWire loop on stdout. */
    ctx->bit_rate = st->vbr ? bitrate * 5 / 8 : bitrate;
    ctx->rc_max_rate = bitrate;
    ctx->rc_buffer_size = (int)(bitrate / 4);
    ctx->colorspace = AVCOL_SPC_BT709;
    ctx->color_primaries = AVCOL_PRI_BT709;
    ctx->color_trc = AVCOL_TRC_BT709;
    ctx->color_range = AVCOL_RANGE_MPEG;
    /* Do NOT set AV_CODEC_FLAG_GLOBAL_HEADER so SPS/PPS are emitted inline in Annex-B. */

    const char *rc_mode = st->vbr ? "VBR" : "CBR";
    if (av_opt_set(ctx->priv_data, "rc_mode", rc_mode, 0) < 0) {
        fprintf(stderr, "tessera-cast-capture: warning: failed to set h264_vaapi rc_mode=%s\n", rc_mode);
    }
    if (av_opt_set(ctx->priv_data, "async_depth", "1", 0) < 0) {
        fprintf(stderr, "tessera-cast-capture: warning: failed to set h264_vaapi async_depth=1\n");
    }

    int ret = avcodec_open2(ctx, codec, NULL);
    if (ret < 0) {
        char errbuf[128];
        av_strerror(ret, errbuf, sizeof(errbuf));
        fprintf(stderr, "tessera-cast-capture: avcodec_open2(h264_vaapi) failed: %s\n", errbuf);
        avcodec_free_context(&ctx);
        return NULL;
    }

    return ctx;
}

static int init_vaapi_and_encoder(struct capture_state *st) {
    int ret = av_hwdevice_ctx_create(&st->hw_device_ctx, AV_HWDEVICE_TYPE_VAAPI,
                                     st->vaapi_device, NULL, 0);
    if (ret < 0) {
        char errbuf[128];
        av_strerror(ret, errbuf, sizeof(errbuf));
        fprintf(stderr, "tessera-cast-capture: VA-API device open failed (%s): %s\n",
                st->vaapi_device, errbuf);
        return EXIT_FALLBACK;
    }

    AVHWDeviceContext *dev_ctx = (AVHWDeviceContext *)st->hw_device_ctx->data;
    AVVAAPIDeviceContext *va_hwctx = (AVVAAPIDeviceContext *)dev_ctx->hwctx;
    st->va_dpy = va_hwctx->display;

    if (!st->shm) {
        /* Create VPP config/context for GPU scale + BGRx->NV12 conversion. */
        VAStatus va_st = vaCreateConfig(st->va_dpy, VAProfileNone, VAEntrypointVideoProc,
                                        NULL, 0, &st->vpp_config);
        if (va_st != VA_STATUS_SUCCESS) {
            fprintf(stderr, "tessera-cast-capture: vaCreateConfig(VPP) failed: %s\n",
                    vaErrorStr(va_st));
            return EXIT_FALLBACK;
        }

        va_st = vaCreateContext(st->va_dpy, st->vpp_config, (int)st->dst_w, (int)st->dst_h,
                                VA_PROGRESSIVE, NULL, 0, &st->vpp_ctx);
        if (va_st != VA_STATUS_SUCCESS) {
            fprintf(stderr, "tessera-cast-capture: vaCreateContext(VPP) failed: %s\n",
                    vaErrorStr(va_st));
            return EXIT_FALLBACK;
        }

    }
    /* Allocate NV12 VA-API frame pool shared with h264_vaapi encoder. */
    st->hw_frames_ctx = av_hwframe_ctx_alloc(st->hw_device_ctx);
    if (!st->hw_frames_ctx) {
        fprintf(stderr, "tessera-cast-capture: av_hwframe_ctx_alloc failed\n");
        return 1;
    }

    AVHWFramesContext *frames = (AVHWFramesContext *)st->hw_frames_ctx->data;
    frames->format = AV_PIX_FMT_VAAPI;
    frames->sw_format = AV_PIX_FMT_NV12;
    frames->width = (int)st->dst_w;
    frames->height = (int)st->dst_h;
    frames->initial_pool_size = 4;

    ret = av_hwframe_ctx_init(st->hw_frames_ctx);
    if (ret < 0) {
        char errbuf[128];
        av_strerror(ret, errbuf, sizeof(errbuf));
        fprintf(stderr, "tessera-cast-capture: av_hwframe_ctx_init failed: %s\n", errbuf);
        return EXIT_FALLBACK;
    }

    st->enc_ctx = open_encoder(st, st->bitrate);
    if (!st->enc_ctx) return EXIT_FALLBACK;
    st->requested_bitrate = st->bitrate;
    st->pkt = av_packet_alloc();
    if (!st->pkt) {
        fprintf(stderr, "tessera-cast-capture: av_packet_alloc failed\n");
        return 1;
    }

    return 0;
}

static bool dmabuf_object_size(int fd, uint32_t offset, uint32_t stride, uint32_t height,
                               uint32_t *out_size) {
    uint64_t min_size = (uint64_t)offset + (uint64_t)stride * (uint64_t)height;
    if (min_size == 0 || min_size > UINT32_MAX) {
        return false;
    }
    off_t cur = lseek(fd, 0, SEEK_CUR);
    off_t end = lseek(fd, 0, SEEK_END);
    if (cur >= 0) {
        (void)lseek(fd, cur, SEEK_SET);
    }
    if (end > 0) {
        if ((uint64_t)end < min_size || end > UINT32_MAX) {
            return false;
        }
        *out_size = (uint32_t)end;
        return true;
    }
    if (end < 0) {
        fprintf(stderr,
                "tessera-cast-capture: lseek(SEEK_END) on DMA-BUF fd failed (%s); using layout size\n",
                strerror(errno));
    }
    *out_size = (uint32_t)min_size;
    return true;
}

static int import_dmabuf(struct capture_state *st, struct pw_buffer *pw_buf,
                                  VASurfaceID *surface) {
    struct spa_buffer *buf = pw_buf->buffer;
    if (!buf || buf->n_datas != 1) {
        return -1;
    }

    struct spa_data *d = &buf->datas[0];
    if (d->type != SPA_DATA_DmaBuf || d->fd < 0) {
        fprintf(stderr, "tessera-cast-capture: unexpected non-DmaBuf buffer (type=%u)\n",
                d->type);
        return EXIT_FALLBACK;
    }

    if (st->src_w == 0 || st->src_h == 0 || st->src_w > UINT16_MAX || st->src_h > UINT16_MAX ||
        st->dst_w == 0 || st->dst_h == 0 || st->dst_w > UINT16_MAX || st->dst_h > UINT16_MAX) {
        fprintf(stderr, "tessera-cast-capture: invalid geometry %ux%u -> %ux%u\n",
                st->src_w, st->src_h, st->dst_w, st->dst_h);
        return EXIT_FALLBACK;
    }

    if (d->chunk && (d->chunk->stride < 0 ||
        (d->chunk->flags & (SPA_CHUNK_FLAG_CORRUPTED | SPA_CHUNK_FLAG_EMPTY)))) return -1;
    uint32_t offset = d->chunk ? d->chunk->offset : 0;
    uint32_t stride = d->chunk && d->chunk->stride > 0 ? (uint32_t)d->chunk->stride : st->src_w * 4;
    if ((uint64_t)stride < (uint64_t)st->src_w * 4) {
        fprintf(stderr, "tessera-cast-capture: invalid DMA-BUF stride %u for width %u\n",
                stride, st->src_w);
        return EXIT_FALLBACK;
    }
    uint32_t obj_size = 0;
    if (!dmabuf_object_size((int)d->fd, offset, stride, st->src_h, &obj_size)) {
        fprintf(stderr, "tessera-cast-capture: DMA-BUF fd size smaller than frame layout\n");
        return EXIT_FALLBACK;
    }

    VADRMPRIMESurfaceDescriptor desc;
    memset(&desc, 0, sizeof(desc));
    desc.fourcc = st->va_fourcc;
    desc.width = st->src_w;
    desc.height = st->src_h;
    desc.num_objects = 1;
    desc.objects[0].fd = (int)d->fd;
    desc.objects[0].size = obj_size;
    desc.objects[0].drm_format_modifier = st->modifier;
    desc.num_layers = 1;
    desc.layers[0].drm_format = st->drm_fourcc;
    desc.layers[0].num_planes = 1;
    desc.layers[0].object_index[0] = 0;
    desc.layers[0].offset[0] = offset;
    desc.layers[0].pitch[0] = stride;

    VASurfaceAttrib attribs[3];
    memset(attribs, 0, sizeof(attribs));
    attribs[0].type = VASurfaceAttribMemoryType;
    attribs[0].flags = VA_SURFACE_ATTRIB_SETTABLE;
    attribs[0].value.type = VAGenericValueTypeInteger;
    attribs[0].value.value.i = VA_SURFACE_ATTRIB_MEM_TYPE_DRM_PRIME_2;
    attribs[1].type = VASurfaceAttribExternalBufferDescriptor;
    attribs[1].flags = VA_SURFACE_ATTRIB_SETTABLE;
    attribs[1].value.type = VAGenericValueTypePointer;
    attribs[1].value.value.p = &desc;
    attribs[2].type = VASurfaceAttribPixelFormat;
    attribs[2].flags = VA_SURFACE_ATTRIB_SETTABLE;
    attribs[2].value.type = VAGenericValueTypeInteger;
    attribs[2].value.value.i = (int32_t)st->va_fourcc;

    VASurfaceID src_surf = VA_INVALID_ID;
    VAStatus va_st = vaCreateSurfaces(st->va_dpy, VA_RT_FORMAT_RGB32, st->src_w, st->src_h,
                                      &src_surf, 1, attribs, 3);
    if (va_st != VA_STATUS_SUCCESS) {
        fprintf(stderr,
                "tessera-cast-capture: vaCreateSurfaces(DRM_PRIME_2 %ux%u fourcc=0x%08x mod=0x%" PRIx64
                ") failed: %s\n",
                st->src_w, st->src_h, st->drm_fourcc, st->modifier, vaErrorStr(va_st));
        return EXIT_FALLBACK;
    }

    *surface = src_surf;
    return 0;
}

/* Mapped RGB has an explicit byte layout. Convert into one reusable
 * BT.709 staging frame, then join the same VA pool as the DMA-BUF path. */
static int import_shm(struct capture_state *st, struct pw_buffer *input,
                      AVFrame **out) {
    const struct spa_buffer *buf = input->buffer;
    if (!buf || buf->n_datas != 1) return -1;
    const struct spa_data *d = buf->datas;
    const struct spa_chunk *chunk = d->chunk;
    if (!d->data || !chunk || (d->type != SPA_DATA_MemFd && d->type != SPA_DATA_MemPtr) ||
        !st->src_w || !st->src_h || st->src_w > 8192 || st->src_h > 8192 ||
        chunk->stride < 0 || (chunk->flags & (SPA_CHUNK_FLAG_CORRUPTED | SPA_CHUNK_FLAG_EMPTY))) return -1;
    uint32_t row = st->src_w * 4;
    uint32_t pitch = chunk->stride ? (uint32_t)chunk->stride : row;
    uint64_t span = (uint64_t)(st->src_h - 1) * pitch + row;
    if (pitch < row || span > chunk->size || chunk->offset > d->maxsize ||
        chunk->size > d->maxsize - chunk->offset) return -1;

    enum AVPixelFormat fmt;
    switch (st->spa_format) {
    case SPA_VIDEO_FORMAT_BGRx: case SPA_VIDEO_FORMAT_BGRA: fmt = AV_PIX_FMT_BGRA; break;
    case SPA_VIDEO_FORMAT_RGBx: case SPA_VIDEO_FORMAT_RGBA: fmt = AV_PIX_FMT_RGBA; break;
    case SPA_VIDEO_FORMAT_xBGR: case SPA_VIDEO_FORMAT_ABGR: fmt = AV_PIX_FMT_ABGR; break;
    case SPA_VIDEO_FORMAT_xRGB: case SPA_VIDEO_FORMAT_ARGB: fmt = AV_PIX_FMT_ARGB; break;
    default: return -1;
    }
    st->scale = sws_getCachedContext(st->scale, st->src_w, st->src_h, fmt,
                                     st->dst_w, st->dst_h, AV_PIX_FMT_NV12,
                                     SWS_BILINEAR, NULL, NULL, NULL);
    const int *bt709 = sws_getCoefficients(SWS_CS_ITU709);
    if (!st->scale || sws_setColorspaceDetails(st->scale, bt709, 1, bt709, 0,
                                                0, 1 << 16, 1 << 16) < 0) return -1;
    if (!st->staging) {
        AVFrame *frame = av_frame_alloc();
        if (!frame) return -1;
        frame->width = st->dst_w;
        frame->height = st->dst_h;
        frame->format = AV_PIX_FMT_NV12;
        if (av_frame_get_buffer(frame, 32) < 0) {
            av_frame_free(&frame);
            return -1;
        }
        st->staging = frame;
    }
    const uint8_t *planes[4] = { (uint8_t *)d->data + chunk->offset };
    int strides[4] = { (int)pitch };
    if (sws_scale(st->scale, planes, strides, 0, st->src_h,
                  st->staging->data, st->staging->linesize) != (int)st->dst_h) return -1;
    AVFrame *frame = av_frame_alloc();
    if (!frame || av_hwframe_get_buffer(st->hw_frames_ctx, frame, 0) < 0 ||
        av_hwframe_transfer_data(frame, st->staging, 0) < 0) {
        av_frame_free(&frame);
        return -1;
    }
    *out = frame;
    return 0;
}

static int convert_to_nv12(struct capture_state *st, struct pw_buffer *input, AVFrame **out_frame) {
    if (st->shm) return import_shm(st, input, out_frame);
    VASurfaceID src_surf = VA_INVALID_ID;
    int result = import_dmabuf(st, input, &src_surf);
    if (result != 0) return result;
    VAStatus va_st;
    AVFrame *dst = av_frame_alloc();
    if (!dst) {
        vaDestroySurfaces(st->va_dpy, &src_surf, 1);
        return -1;
    }

    int ret = av_hwframe_get_buffer(st->hw_frames_ctx, dst, 0);
    if (ret < 0) {
        av_frame_free(&dst);
        vaDestroySurfaces(st->va_dpy, &src_surf, 1);
        return -1;
    }

    VASurfaceID dst_surf = (VASurfaceID)(uintptr_t)dst->data[3];

    VARectangle src_rect = {0, 0, (unsigned short)st->src_w, (unsigned short)st->src_h};
    VARectangle dst_rect = {0, 0, (unsigned short)st->dst_w, (unsigned short)st->dst_h};

    VAProcPipelineParameterBuffer params;
    memset(&params, 0, sizeof(params));
    params.surface = src_surf;
    params.surface_region = &src_rect;
    params.output_region = &dst_rect;
    params.output_background_color = 0xff000000;
    params.filter_flags = VA_FILTER_SCALING_DEFAULT;
    params.surface_color_standard = VAProcColorStandardSRGB;
    params.output_color_standard = VAProcColorStandardBT709;
    params.input_color_properties.color_range = VA_SOURCE_RANGE_FULL;
    params.output_color_properties.color_range = VA_SOURCE_RANGE_REDUCED;

    VABufferID param_buf = VA_INVALID_ID;
    va_st = vaCreateBuffer(st->va_dpy, st->vpp_ctx, VAProcPipelineParameterBufferType,
                           sizeof(params), 1, &params, &param_buf);
    if (va_st != VA_STATUS_SUCCESS) {
        fprintf(stderr, "tessera-cast-capture: vaCreateBuffer(VPP) failed: %s\n",
                vaErrorStr(va_st));
        av_frame_free(&dst);
        vaDestroySurfaces(st->va_dpy, &src_surf, 1);
        return EXIT_FALLBACK;
    }

    va_st = vaBeginPicture(st->va_dpy, st->vpp_ctx, dst_surf);
    if (va_st == VA_STATUS_SUCCESS) {
        va_st = vaRenderPicture(st->va_dpy, st->vpp_ctx, &param_buf, 1);
    }
    if (va_st == VA_STATUS_SUCCESS) {
        va_st = vaEndPicture(st->va_dpy, st->vpp_ctx);
    }
    if (va_st == VA_STATUS_SUCCESS) {
        /* Wait for VPP read of src_surf before PipeWire reuses the compositor slot. */
        va_st = vaSyncSurface(st->va_dpy, dst_surf);
    }

    vaDestroyBuffer(st->va_dpy, param_buf);
    vaDestroySurfaces(st->va_dpy, &src_surf, 1);

    if (va_st != VA_STATUS_SUCCESS) {
        fprintf(stderr, "tessera-cast-capture: VA-API VPP failed: %s\n", vaErrorStr(va_st));
        av_frame_free(&dst);
        return EXIT_FALLBACK;
    }

    *out_frame = dst;
    return 0;
}

static uint64_t monotonic_us(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000 + ts.tv_nsec / 1000;
}

static uint32_t elapsed_be(uint64_t end, uint64_t start) {
    uint64_t delta = end >= start ? end - start : 0;
    return htobe32(delta > UINT32_MAX ? UINT32_MAX : (uint32_t)delta);
}

static bool publish_packet(struct capture_state *st) {
    /* Preserve AVPacket boundaries for live casting. A raw Annex-B
     * consumer has to wait for the next picture to find the end. */
    uint32_t len = (uint32_t)st->pkt->size;
    /* Live: status, big-endian u64 timestamp and four u32 words. Bit 7 marks a repeat.
     * The timestamp is Portal publication time, or local dequeue time
     * when the producer has no usable CLOCK_MONOTONIC timestamp. */
    uint64_t queued = htobe64(st->queued_us);
    uint32_t timing[] = {
        elapsed_be(st->import_us, st->queued_us),
        elapsed_be(st->encode_us, st->import_us),
        elapsed_be(monotonic_us(), st->encode_us), htobe32(len)
    };
    uint8_t status = (uint8_t)(st->bitrate / 1000000) | (st->repeated ? 128 : 0);
    bool ok = (!st->pull ||
               (write_all(STDOUT_FILENO, &status, 1) &&
                write_all(STDOUT_FILENO, (uint8_t *)&queued, sizeof(queued)) &&
                write_all(STDOUT_FILENO, (uint8_t *)timing, sizeof(timing)))) &&
              write_all(STDOUT_FILENO, st->pkt->data, len);
    av_packet_unref(st->pkt);
    if (!ok) {
        /* Downstream closed stdout pipe: clean shutdown. */
        request_quit(st, 0);
        return false;
    }
    st->frames_encoded++;
    return true;
}

static bool drain_encoded_packets(struct capture_state *st) {
    while (true) {
        int ret = avcodec_receive_packet(st->enc_ctx, st->pkt);
        if (ret == AVERROR(EAGAIN) || ret == AVERROR_EOF) {
            return true;
        }
        if (ret < 0) {
            char errbuf[128];
            av_strerror(ret, errbuf, sizeof(errbuf));
            fprintf(stderr, "tessera-cast-capture: avcodec_receive_packet failed: %s\n", errbuf);
            return false;
        }
        if (!publish_packet(st)) return false;
    }
}

/* A key flag alone does not guarantee that a decoder can start a new
 * reference chain here. Require inline Annex-B parameter sets before IDR. */
static bool starts_reference_chain(const AVPacket *packet) {
    bool sps = false, pps = false;
    const uint8_t *data = packet->data;
    for (int i = 0; i < packet->size - 3; ++i) {
        if (data[i] || data[i + 1] || data[i + 2] != 1) continue;
        switch (data[i + 3] & 31) {
        case 7: sps = true; break;
        case 8: pps = true; break;
        case 5: return sps && pps;
        case 1: return false;
        }
    }
    return false;
}

static bool encode_frame(struct capture_state *st, AVFrame *src_hw_frame) {
    AVFrame *send = av_frame_alloc();
    if (!send) {
        return false;
    }
    if (av_frame_ref(send, src_hw_frame) < 0) {
        av_frame_free(&send);
        return false;
    }
    send->pts = st->next_pts++;

    /* VA-API encoders need not honor bit_rate changes after open. Trial
     * the next picture on a fresh encoder sharing the same VA frame pool.
     * Commit only a synchronous IDR, with the old reference chain intact
     * on failure. The reply reports the actual peak in either case. */
    if (st->pull && st->requested_bitrate != st->bitrate) {
        AVCodecContext *candidate = open_encoder(st, st->requested_bitrate);
        if (candidate && avcodec_send_frame(candidate, send) == 0 &&
            avcodec_receive_packet(candidate, st->pkt) == 0 &&
            starts_reference_chain(st->pkt)) {
            av_frame_free(&send);
            avcodec_free_context(&st->enc_ctx);
            st->enc_ctx = candidate;
            st->bitrate = st->requested_bitrate;
            return publish_packet(st);
        }
        av_packet_unref(st->pkt);
        avcodec_free_context(&candidate);
        st->requested_bitrate = st->bitrate;
    }
    int ret = avcodec_send_frame(st->enc_ctx, send);
    if (ret == AVERROR(EAGAIN)) {
        if (!drain_encoded_packets(st)) {
            av_frame_free(&send);
            return false;
        }
        ret = avcodec_send_frame(st->enc_ctx, send);
    }
    av_frame_free(&send);
    if (ret < 0) {
        char errbuf[128];
        av_strerror(ret, errbuf, sizeof(errbuf));
        fprintf(stderr, "tessera-cast-capture: avcodec_send_frame failed: %s\n", errbuf);
        return false;
    }

    return drain_encoded_packets(st);
}

static void process_latest_and_encode(struct capture_state *st) {
    if (st->quitting) {
        return;
    }

    st->import_us = monotonic_us();
    st->repeated = true;
    if (st->pending_buf) {
        struct pw_buffer *buf = st->pending_buf;
        st->pending_buf = NULL;

        AVFrame *nv12 = NULL;
        int rc = convert_to_nv12(st, buf, &nv12);
        pw_stream_queue_buffer(st->stream, buf);

        if (rc == EXIT_FALLBACK) {
            request_quit(st, EXIT_FALLBACK);
            return;
        }
        if (rc < 0) {
            fprintf(stderr, "tessera-cast-capture: failed to import/convert PipeWire frame\n");
            if (!st->got_first_frame) {
                request_quit(st, EXIT_FALLBACK);
                return;
            }
        }
        if (rc == 0 && nv12) {
            st->repeated = false;
            if (!st->got_first_frame) {
                st->got_first_frame = true;
                if (st->timeout_timer) {
                    pw_loop_update_timer(pw_main_loop_get_loop(st->loop),
                                         st->timeout_timer, NULL, NULL, false);
                }
                fprintf(stderr,
                        "tessera-cast-capture: %s active (%ux%u mod=0x%" PRIx64
                        " -> %ux%u NV12 @ %u fps)\n",
                        st->shm ? "SHM" : "DMA-BUF", st->src_w, st->src_h, st->modifier, st->dst_w, st->dst_h, st->fps);
            }
            av_frame_free(&st->last_nv12);
            st->last_nv12 = nv12;
        }
    }

    if (st->last_nv12 && !st->quitting) {
        st->encode_us = monotonic_us();
        uint64_t before = st->frames_encoded;
        if (!encode_frame(st, st->last_nv12)) {
            if (!st->quitting) request_quit(st, 1);
        } else if (st->pull && st->frames_encoded != before + 1) {
            /* A delayed encoder would deadlock a one-request/one-AU stream. */
            fprintf(stderr, "tessera-cast-capture: encoder requires lookahead\n");
            request_quit(st, 1);
        }
    }
}

/* The first frame bootstraps capture. After that the media
 * clock grants one encode at a time. Keep draining PipeWire in between. */
static void update_demand(struct capture_state *st, uint32_t stride);

static void on_request(void *userdata, int fd, uint32_t mask) {
    struct capture_state *st = userdata;
    if (!(mask & SPA_IO_IN)) {
        request_quit(st, 0);
        return;
    }
    uint8_t token;
    ssize_t n = read(fd, &token, 1);
    if (n < 0 && (errno == EINTR || errno == EAGAIN)) return;
    if (n == 0) {
        request_quit(st, 0);
    } else if (n != 1 || (token & 31) < 1 || (token & 31) > 20 || token >= 128 || !st->got_first_frame) {
        request_quit(st, 1);
    } else {
        st->requested_bitrate = (int64_t)(token & 31) * 1000000;
        update_demand(st, 1 + (token >> 5));
        process_latest_and_encode(st);
    }
}

static void on_frame_timer(void *userdata, uint64_t expirations) {
    (void)expirations;
    struct capture_state *st = userdata;
    process_latest_and_encode(st);
}

static void on_timeout_timer(void *userdata, uint64_t expirations) {
    (void)expirations;
    struct capture_state *st = userdata;
    if (!st->got_first_frame) {
        fprintf(stderr,
                "tessera-cast-capture: timed out waiting for PipeWire frame\n");
        request_quit(st, EXIT_FALLBACK);
    }
}

static void on_signal(void *userdata, int signal_number) {
    (void)signal_number;
    struct capture_state *st = userdata;
    request_quit(st, 0);
}

enum format_offer { OFFER_DMABUF, OFFER_FIXED_DMABUF, OFFER_SHM };

static const struct spa_pod *build_format_pod(struct spa_pod_builder *b,
                                              const struct capture_state *st,
                                              enum format_offer offer) {
    bool fixated = offer == OFFER_FIXED_DMABUF;
    uint32_t fps = st->fps;
    struct spa_pod_frame f[2];
    spa_pod_builder_push_object(b, &f[0], SPA_TYPE_OBJECT_Format, SPA_PARAM_EnumFormat);
    spa_pod_builder_add(b,
                        SPA_FORMAT_mediaType, SPA_POD_Id(SPA_MEDIA_TYPE_video),
                        SPA_FORMAT_mediaSubtype, SPA_POD_Id(SPA_MEDIA_SUBTYPE_raw),
                        0);

    if (fixated) {
        spa_pod_builder_add(b, SPA_FORMAT_VIDEO_format, SPA_POD_Id(st->spa_format), 0);
        spa_pod_builder_prop(b, SPA_FORMAT_VIDEO_modifier, SPA_POD_PROP_FLAG_MANDATORY);
        spa_pod_builder_long(b, (int64_t)st->modifier);
    } else {
        spa_pod_builder_add(b,
                            SPA_FORMAT_VIDEO_format,
                            SPA_POD_CHOICE_ENUM_Id(9,
                                                   SPA_VIDEO_FORMAT_BGRx,
                                                   SPA_VIDEO_FORMAT_BGRx,
                                                   SPA_VIDEO_FORMAT_BGRA,
                                                   SPA_VIDEO_FORMAT_RGBx,
                                                   SPA_VIDEO_FORMAT_RGBA,
                                                   SPA_VIDEO_FORMAT_xBGR,
                                                   SPA_VIDEO_FORMAT_ABGR,
                                                   SPA_VIDEO_FORMAT_xRGB,
                                                   SPA_VIDEO_FORMAT_ARGB),
                            0);
        if (offer == OFFER_DMABUF) {
            spa_pod_builder_prop(b, SPA_FORMAT_VIDEO_modifier,
                                 SPA_POD_PROP_FLAG_MANDATORY | SPA_POD_PROP_FLAG_DONT_FIXATE);
            spa_pod_builder_push_choice(b, &f[1], SPA_CHOICE_Enum, 0);
            /* Only single-plane modifiers are advertised: import_dmabuf
             * imports plane 0 only, so CCS/aux-plane modifiers would fail. */
            const uint64_t mods[] = {
                I915_FORMAT_MOD_Y_TILED,
                I915_FORMAT_MOD_X_TILED,
                I915_FORMAT_MOD_4_TILED,
                I915_FORMAT_MOD_Yf_TILED,
                DRM_FORMAT_MOD_LINEAR,
            };
            /* First entry is the default. */
            spa_pod_builder_long(b, (int64_t)mods[0]);
            for (size_t i = 0; i < sizeof(mods) / sizeof(mods[0]); i++) {
                spa_pod_builder_long(b, (int64_t)mods[i]);
            }
            spa_pod_builder_pop(b, &f[1]);
        }
    }

    if (fixated) {
        spa_pod_builder_add(b,
                            SPA_FORMAT_VIDEO_size,
                            SPA_POD_Rectangle(&SPA_RECTANGLE(st->src_w, st->src_h)),
                            0);
    } else {
        spa_pod_builder_add(b,
                            SPA_FORMAT_VIDEO_size,
                            SPA_POD_CHOICE_RANGE_Rectangle(
                                &SPA_RECTANGLE(1920, 1080),
                                &SPA_RECTANGLE(1, 1),
                                &SPA_RECTANGLE(8192, 8192)),
                            0);
    }
    if (st->pull) {
        spa_pod_builder_add(b, SPA_FORMAT_VIDEO_framerate,
                            SPA_POD_Fraction(&SPA_FRACTION(fps, st->stride)), 0);
    } else {
        spa_pod_builder_add(b, SPA_FORMAT_VIDEO_framerate,
                            SPA_POD_CHOICE_RANGE_Fraction(&SPA_FRACTION(fps, 1),
                                &SPA_FRACTION(0, 1), &SPA_FRACTION(360, 1)), 0);
    }
    return spa_pod_builder_pop(b, &f[0]);
}

/* A failed PipeWire link may destroy the producer. Offer both supported
 * transports in preference order, for live capture and recording alike.
 * Explicitly mapped input never needs a VPP context. */
static uint32_t initial_formats(struct spa_pod_builder *b, const struct capture_state *st,
                                const struct spa_pod *params[2]) {
    uint32_t count = 0;
    if (!st->shm) params[count++] = build_format_pod(b, st, OFFER_DMABUF);
    params[count++] = build_format_pod(b, st, OFFER_SHM);
    for (uint32_t i = 0; i < count; ++i) {
        if (!params[i]) return 0;
    }
    return count;
}

/* Keep the codec's declared frame rate. Ask PipeWire to change only
 * capture demand, without changing the desktop geometry. */
static void update_demand(struct capture_state *st, uint32_t stride) {
    if (stride == st->stride || !st->stream) return;
    uint32_t old = st->stride;
    st->stride = stride;
    uint8_t storage[1024];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(storage, sizeof(storage));
    const struct spa_pod *format = build_format_pod(
        &b, st, st->shm ? OFFER_SHM : OFFER_FIXED_DMABUF);
    if (!format || pw_stream_update_params(st->stream, &format, 1) < 0) {
        st->stride = old;
        fprintf(stderr, "tessera-cast-capture: producer cadence update failed\n");
    }
}

static const struct spa_pod *build_buffers_pod(struct spa_pod_builder *b, bool shm) {
    return spa_pod_builder_add_object(
        b, SPA_TYPE_OBJECT_ParamBuffers, SPA_PARAM_Buffers,
        SPA_PARAM_BUFFERS_buffers, SPA_POD_CHOICE_RANGE_Int(3, 2, 8),
        SPA_PARAM_BUFFERS_blocks, SPA_POD_Int(1),
        SPA_PARAM_BUFFERS_dataType, SPA_POD_Int(shm ? (1 << SPA_DATA_MemFd) | (1 << SPA_DATA_MemPtr) : (1 << SPA_DATA_DmaBuf)));
}

static const struct spa_pod *build_header_meta_pod(struct spa_pod_builder *b) {
    return spa_pod_builder_add_object(
        b, SPA_TYPE_OBJECT_ParamMeta, SPA_PARAM_Meta,
        SPA_PARAM_META_type, SPA_POD_Id(SPA_META_Header),
        SPA_PARAM_META_size, SPA_POD_Int(sizeof(struct spa_meta_header)));
}

static void on_param_changed(void *userdata, uint32_t id, const struct spa_pod *param) {
    struct capture_state *st = userdata;
    if (!param || id != SPA_PARAM_Format) {
        return;
    }

    struct spa_video_info info;
    memset(&info, 0, sizeof(info));
    if (spa_format_parse(param, &info.media_type, &info.media_subtype) < 0) {
        return;
    }
    if (info.media_type != SPA_MEDIA_TYPE_video || info.media_subtype != SPA_MEDIA_SUBTYPE_raw) {
        return;
    }

    struct spa_video_info_raw raw;
    memset(&raw, 0, sizeof(raw));
    if (spa_format_video_raw_parse(param, &raw) < 0) {
        fprintf(stderr, "tessera-cast-capture: failed to parse SPA raw video format\n");
        request_quit(st, EXIT_FALLBACK);
        return;
    }

    const struct spa_pod_prop *mod_prop = spa_pod_find_prop(param, NULL, SPA_FORMAT_VIDEO_modifier);
    bool shm = mod_prop == NULL;
    if (!shm && st->vpp_ctx == VA_INVALID_ID) {
        fprintf(stderr, "tessera-cast-capture: unexpected PipeWire memory layout\n");
        request_quit(st, EXIT_FALLBACK);
        return;
    }

    uint32_t fourcc = drm_fourcc_for_spa(raw.format);
    uint32_t va_fourcc = va_fourcc_for_spa(raw.format);
    if (fourcc == 0 || va_fourcc == 0) {
        fprintf(stderr, "tessera-cast-capture: unsupported SPA video format %u\n", raw.format);
        request_quit(st, EXIT_FALLBACK);
        return;
    }

    if (raw.size.width == 0 || raw.size.height == 0 || raw.size.width > 8192 ||
        raw.size.height > 8192) {
        fprintf(stderr, "tessera-cast-capture: unsupported negotiated size %ux%u\n",
                raw.size.width, raw.size.height);
        request_quit(st, EXIT_FALLBACK);
        return;
    }

    release_pending_buffer(st);
    if (shm) st->modifier_fixated = false;
    st->shm = shm;
    st->spa_format = raw.format;
    st->drm_fourcc = fourcc;
    st->va_fourcc = va_fourcc;
    st->src_w = raw.size.width;
    st->src_h = raw.size.height;
    st->modifier = (uint64_t)raw.modifier;

    uint8_t buffer[1024];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(buffer, sizeof(buffer));
    const struct spa_pod *params[3];
    uint32_t n_params = 0;

    if (mod_prop && (mod_prop->flags & SPA_POD_PROP_FLAG_DONT_FIXATE) && !st->modifier_fixated) {
        st->modifier_fixated = true;
        params[n_params++] = build_format_pod(&b, st, OFFER_FIXED_DMABUF);
    }
    params[n_params++] = build_buffers_pod(&b, st->shm);
    params[n_params++] = build_header_meta_pod(&b);
    if (b.state.offset > b.size) {
        fprintf(stderr, "tessera-cast-capture: SPA pod buffer overflow (%u > %u)\n",
                b.state.offset, b.size);
        request_quit(st, EXIT_FALLBACK);
        return;
    }
    if (pw_stream_update_params(st->stream, params, n_params) < 0) {
        fprintf(stderr, "tessera-cast-capture: pw_stream_update_params failed\n");
        request_quit(st, EXIT_FALLBACK);
    }
}

static void on_state_changed(void *userdata, enum pw_stream_state old_state,
                             enum pw_stream_state state, const char *error) {
    (void)old_state;
    struct capture_state *st = userdata;
    if (state == PW_STREAM_STATE_ERROR) {
        release_pending_buffer(st);
        fprintf(stderr, "tessera-cast-capture: PipeWire stream error: %s\n",
                error ? error : "unknown");
        request_quit(st, st->got_first_frame ? 1 : EXIT_FALLBACK);
    } else if (state == PW_STREAM_STATE_UNCONNECTED) {
        release_pending_buffer(st);
        if (st->got_first_frame) {
            request_quit(st, 0);
        }
    }
}

static void on_process(void *userdata) {
    struct capture_state *st = userdata;
    struct pw_buffer *latest = NULL;
    struct pw_buffer *b;

    /* Drain queued buffers keeping only the newest frame (leaky downstream). */
    while ((b = pw_stream_dequeue_buffer(st->stream)) != NULL) {
        if (latest) {
            pw_stream_queue_buffer(st->stream, latest);
        }
        latest = b;
    }

    if (!latest) {
        return;
    }

    if (st->pending_buf) {
        pw_stream_queue_buffer(st->stream, st->pending_buf);
    }
    st->pending_buf = latest;
    st->queued_us = monotonic_us();
    struct spa_meta_header *header = spa_buffer_find_meta_data(
        latest->buffer, SPA_META_Header, sizeof(struct spa_meta_header));
    if (header && header->pts > 0) {
        uint64_t published = (uint64_t)header->pts / 1000;
        if (published <= st->queued_us && st->queued_us - published < 10000000)
            st->queued_us = published;
    }

    /* Immediately encode the very first frame so startup latency is minimal. */
    if (!st->got_first_frame) {
        process_latest_and_encode(st);
    }
}

static void on_core_error(void *userdata, uint32_t id, int seq, int res, const char *message) {
    (void)id;
    (void)seq;
    struct capture_state *st = userdata;
    fprintf(stderr, "tessera-cast-capture: PipeWire core error (%d): %s\n",
            res, message ? message : "unknown");
    request_quit(st, st->got_first_frame ? 1 : EXIT_FALLBACK);
}

static void on_remove_buffer(void *userdata, struct pw_buffer *buffer) {
    struct capture_state *st = userdata;
    if (st->pending_buf == buffer) st->pending_buf = NULL;
}

static const struct pw_stream_events STREAM_EVENTS = {
    PW_VERSION_STREAM_EVENTS,
    .state_changed = on_state_changed,
    .param_changed = on_param_changed,
    .process = on_process,
    .remove_buffer = on_remove_buffer,
};

static const struct pw_core_events CORE_EVENTS = {
    PW_VERSION_CORE_EVENTS,
    .error = on_core_error,
};

static void cleanup(struct capture_state *st) {
    release_pending_buffer(st);

    if (st->loop) {
        struct pw_loop *pwl = pw_main_loop_get_loop(st->loop);
        if (st->requests) {
            pw_loop_destroy_source(pwl, st->requests);
        }
        if (st->frame_timer) {
            pw_loop_destroy_source(pwl, st->frame_timer);
        }
        if (st->timeout_timer) {
            pw_loop_destroy_source(pwl, st->timeout_timer);
        }
        if (st->sigint_src) {
            pw_loop_destroy_source(pwl, st->sigint_src);
        }
        if (st->sigterm_src) {
            pw_loop_destroy_source(pwl, st->sigterm_src);
        }
    }

    if (st->stream) {
        spa_hook_remove(&st->stream_listener);
        pw_stream_destroy(st->stream);
    }
    if (st->core) {
        spa_hook_remove(&st->core_listener);
        pw_core_disconnect(st->core);
    }
    if (st->context) {
        pw_context_destroy(st->context);
    }
    if (st->loop) {
        pw_main_loop_destroy(st->loop);
    }
    pw_deinit();

    av_frame_free(&st->last_nv12);
    sws_freeContext(st->scale);
    av_frame_free(&st->staging);
    av_packet_free(&st->pkt);
    avcodec_free_context(&st->enc_ctx);
    av_buffer_unref(&st->hw_frames_ctx);

    if (st->va_dpy) {
        if (st->vpp_ctx != VA_INVALID_ID) {
            vaDestroyContext(st->va_dpy, st->vpp_ctx);
        }
        if (st->vpp_config != VA_INVALID_ID) {
            vaDestroyConfig(st->va_dpy, st->vpp_config);
        }
    }
    av_buffer_unref(&st->hw_device_ctx);
}

static bool parse_u32(const char *s, uint32_t *out) {
    if (!s || !*s) {
        return false;
    }
    char *end = NULL;
    errno = 0;
    unsigned long v = strtoul(s, &end, 10);
    if (errno != 0 || *end != '\0' || v > UINT32_MAX) {
        return false;
    }
    *out = (uint32_t)v;
    return true;
}

int tessera_cast_capture_main(int argc, const char *const *argv) {
    struct capture_state st;
    memset(&st, 0, sizeof(st));
    st.vpp_config = VA_INVALID_ID;
    st.vpp_ctx = VA_INVALID_ID;
    st.vaapi_device = "/dev/dri/renderD128";
    st.bitrate = 4000000;
    st.profile = AV_PROFILE_H264_MAIN;
    st.fps = 30;
    st.stride = 1;
    st.dst_w = 1920;
    st.dst_h = 1080;

    bool has_node = false;
    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--node") == 0) {
            if (i + 1 >= argc || !parse_u32(argv[++i], &st.node_id)) {
                fprintf(stderr, "tessera-cast-capture: invalid or missing --node value\n");
                return 1;
            }
            has_node = true;
        } else if (strcmp(argv[i], "--width") == 0) {
            if (i + 1 >= argc || !parse_u32(argv[++i], &st.dst_w) || st.dst_w == 0) {
                fprintf(stderr, "tessera-cast-capture: invalid or missing --width value\n");
                return 1;
            }
        } else if (strcmp(argv[i], "--height") == 0) {
            if (i + 1 >= argc || !parse_u32(argv[++i], &st.dst_h) || st.dst_h == 0) {
                fprintf(stderr, "tessera-cast-capture: invalid or missing --height value\n");
                return 1;
            }
        } else if (strcmp(argv[i], "--fps") == 0) {
            if (i + 1 >= argc || !parse_u32(argv[++i], &st.fps) || st.fps == 0 || st.fps > 120) {
                fprintf(stderr, "tessera-cast-capture: invalid or missing --fps value (1..120)\n");
                return 1;
            }
        } else if (strcmp(argv[i], "--vbr") == 0) {
            st.vbr = true;
        } else if (strcmp(argv[i], "--shm") == 0) {
            st.shm = true;
        } else if (strcmp(argv[i], "--live-v2") == 0) {
            st.pull = true;
        } else if (strcmp(argv[i], "--profile") == 0) {
            if (++i < argc && strcmp(argv[i], "constrained_baseline") == 0) {
                st.profile = AV_PROFILE_H264_CONSTRAINED_BASELINE;
            } else if (i < argc && strcmp(argv[i], "high") == 0) {
                st.profile = AV_PROFILE_H264_HIGH;
            } else {
                fprintf(stderr, "tessera-cast-capture: expected --profile constrained_baseline|high\n");
                return 1;
            }
        } else if (strcmp(argv[i], "--device") == 0) {
            if (i + 1 >= argc) {
                fprintf(stderr, "tessera-cast-capture: missing --device value\n");
                return 1;
            }
            st.vaapi_device = argv[++i];
        } else if (strcmp(argv[i], "--bitrate") == 0) {
            uint32_t br = 0;
            if (i + 1 >= argc || !parse_u32(argv[++i], &br) || br < 100000 || br > 100000000) {
                fprintf(stderr, "tessera-cast-capture: invalid or missing --bitrate value (100000..100000000)\n");
                return 1;
            }
            st.bitrate = (int64_t)br;
        } else {
            fprintf(stderr, "tessera-cast-capture: unknown argument: %s\n", argv[i]);
            return 1;
        }
    }

    if (!has_node || st.dst_w > 8192 || st.dst_h > 8192 || (st.pull && (st.bitrate % 1000000 || st.bitrate > 20000000))) {
        fprintf(stderr,
                "usage: tessera-cast-capture --node <id> [--width <w>] [--height <h>] "
                "[--fps <fps>] [--live-v2] [--shm] [--vbr] [--profile constrained_baseline|high] [--device <drm-node>] [--bitrate <bps>]\n");
        return 1;
    }

    /* Broken stdout pipe should stop us cleanly instead of raising SIGPIPE. */
    signal(SIGPIPE, SIG_IGN);

    pw_init(NULL, NULL);

    int rc = init_vaapi_and_encoder(&st);
    if (rc != 0) {
        cleanup(&st);
        return rc;
    }

    st.loop = pw_main_loop_new(NULL);
    if (!st.loop) {
        fprintf(stderr, "tessera-cast-capture: pw_main_loop_new failed\n");
        cleanup(&st);
        return EXIT_FALLBACK;
    }

    struct pw_loop *pwl = pw_main_loop_get_loop(st.loop);
    st.sigint_src = pw_loop_add_signal(pwl, SIGINT, on_signal, &st);
    st.sigterm_src = pw_loop_add_signal(pwl, SIGTERM, on_signal, &st);

    st.context = pw_context_new(pwl, NULL, 0);
    if (!st.context) {
        fprintf(stderr, "tessera-cast-capture: pw_context_new failed\n");
        cleanup(&st);
        return EXIT_FALLBACK;
    }

    st.core = pw_context_connect(st.context, NULL, 0);
    if (!st.core) {
        fprintf(stderr, "tessera-cast-capture: pw_context_connect failed\n");
        cleanup(&st);
        return EXIT_FALLBACK;
    }
    pw_core_add_listener(st.core, &st.core_listener, &CORE_EVENTS, &st);

    struct pw_properties *props = pw_properties_new(
        PW_KEY_MEDIA_TYPE, "Video",
        PW_KEY_MEDIA_CATEGORY, "Capture",
        PW_KEY_MEDIA_ROLE, "Screen",
        PW_KEY_APP_NAME, "tessera-cast",
        NULL);
    st.stream = pw_stream_new(st.core, "tessera-cast-capture", props);
    if (!st.stream) {
        fprintf(stderr, "tessera-cast-capture: pw_stream_new failed\n");
        cleanup(&st);
        return EXIT_FALLBACK;
    }
    pw_stream_add_listener(st.stream, &st.stream_listener, &STREAM_EVENTS, &st);

    uint8_t pod_buf[2048];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(pod_buf, sizeof(pod_buf));
    const struct spa_pod *params[2];
    uint32_t count = initial_formats(&b, &st, params);
    if (!count) {
        fprintf(stderr, "tessera-cast-capture: cannot build input formats\n");
        cleanup(&st);
        return EXIT_FALLBACK;
    }
    int conn = pw_stream_connect(st.stream, PW_DIRECTION_INPUT, st.node_id,
                                 PW_STREAM_FLAG_AUTOCONNECT | PW_STREAM_FLAG_MAP_BUFFERS,
                                 params, count);
    if (conn < 0) {
        fprintf(stderr, "tessera-cast-capture: pw_stream_connect failed: %d\n", conn);
        cleanup(&st);
        return EXIT_FALLBACK;
    }

    if (st.pull) {
        st.requests = pw_loop_add_io(pwl, STDIN_FILENO, SPA_IO_IN | SPA_IO_HUP | SPA_IO_ERR,
                                     false, on_request, &st);
        if (!st.requests) {
            cleanup(&st);
            return EXIT_FALLBACK;
        }
    } else {
        /* Recordings keep their own clock, including on a static desktop. */
        uint64_t period_ns = 1000000000ULL / st.fps;
        struct timespec interval = {
            (time_t)(period_ns / 1000000000ULL),
            (long)(period_ns % 1000000000ULL),
        };
        st.frame_timer = pw_loop_add_timer(pwl, on_frame_timer, &st);
        if (!st.frame_timer ||
            pw_loop_update_timer(pwl, st.frame_timer, &interval, &interval, false) < 0) {
            cleanup(&st);
            return EXIT_FALLBACK;
        }
    }

    /* Bound negotiation and first import for both input paths. */
    struct timespec timeout = {5, 0};
    st.timeout_timer = pw_loop_add_timer(pwl, on_timeout_timer, &st);
    if (st.timeout_timer) {
        pw_loop_update_timer(pwl, st.timeout_timer, &timeout, NULL, false);
    }

    pw_main_loop_run(st.loop);

    /* Flush any buffered packets on clean shutdown so MP4/MKV muxers get complete frames. */
    if (!st.pull && st.exit_code == 0 && st.enc_ctx && st.frames_encoded > 0) {
        if (avcodec_send_frame(st.enc_ctx, NULL) == 0) {
            (void)drain_encoded_packets(&st);
        }
    }

    int exit_code = st.exit_code;
    cleanup(&st);
    return exit_code;
}
