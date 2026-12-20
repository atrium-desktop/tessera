/* Hardware acceptance harness. No PipeWire graph, desktop or radio required.
 * Exercise the real VA pool, frame grants and encoder replacement path. */
#include "../src/capture.c"
#include <assert.h>
#include <fcntl.h>
#include <gbm.h>

// A synthetic producer owns the two buffers. Exercise the actual import
// and grant callbacks with only the PipeWire queue handoff intercepted.
static struct pw_buffer *outstanding;
int __wrap_pw_stream_queue_buffer(struct pw_stream *stream, struct pw_buffer *buffer) {
    assert(buffer && buffer == outstanding);
    outstanding = NULL;
    return 0;
}

static void check_offers(bool live, bool shm) {
    struct capture_state state = {.fps = 60, .stride = 1, .pull = live, .shm = shm};
    uint8_t storage[2048];
    struct spa_pod_builder b = SPA_POD_BUILDER_INIT(storage, sizeof(storage));
    const struct spa_pod *params[2];
    uint32_t count = initial_formats(&b, &state, params);
    assert(count == (shm ? 1 : 2));
    for (uint32_t i = 0; i < count; ++i) {
        const struct spa_pod_prop *mod =
            spa_pod_find_prop(params[i], NULL, SPA_FORMAT_VIDEO_modifier);
        assert((mod != NULL) == (!shm && i == 0));
        if (mod) assert(mod->flags & SPA_POD_PROP_FLAG_MANDATORY);
    }
}

int main(int argc, char **argv) {
    uint8_t headers[] = {0, 0, 1, 7, 0, 0, 0, 1, 8, 0, 0, 1, 5};
    AVPacket packet = {.data = headers, .size = sizeof(headers)};
    assert(starts_reference_chain(&packet));
    packet.data += 4;
    packet.size -= 4;
    assert(!starts_reference_chain(&packet));
    struct capture_state st = {
        .dst_w = 1280,
        .dst_h = 720,
        .fps = 60,
        .stride = 1,
        .bitrate = 4000000,
        .profile = AV_PROFILE_H264_HIGH,
        .vbr = true,
        .pull = true,
        .vaapi_device = "/dev/dri/renderD128",
        .vpp_config = VA_INVALID_ID,
        .vpp_ctx = VA_INVALID_ID,
    };
    if (argc == 2 && strcmp(argv[1], "1080p30") == 0) {
        st.dst_w = 1920;
        st.dst_h = 1080;
        st.fps = 30;
        st.profile = AV_PROFILE_H264_CONSTRAINED_BASELINE;
    }
    pw_init(NULL, NULL);
    check_offers(true, false);
    check_offers(true, true);
    check_offers(false, false);
    check_offers(false, true);
    st.spa_format = SPA_VIDEO_FORMAT_BGRx;
    st.src_w = st.dst_w;
    st.src_h = st.dst_h;
    st.modifier = DRM_FORMAT_MOD_LINEAR;
    for (int fixed = 0; fixed <= 1; ++fixed) {
        st.stride = fixed ? 3 : 1;
        uint8_t storage[1024];
        struct spa_pod_builder b = SPA_POD_BUILDER_INIT(storage, sizeof(storage));
        const struct spa_pod *format = build_format_pod(
            &b, &st, fixed ? OFFER_FIXED_DMABUF : OFFER_DMABUF);
        const struct spa_pod_prop *rate =
            spa_pod_find_prop(format, NULL, SPA_FORMAT_VIDEO_framerate);
        struct spa_fraction fraction;
        assert(rate && spa_pod_get_fraction(&rate->value, &fraction) == 0);
        assert(fraction.num == st.fps && fraction.denom == st.stride);
    }
    st.stride = 1;
    if (init_vaapi_and_encoder(&st) != 0) {
        cleanup(&st);
        return EXIT_FAILURE;
    }
    /* Exercise the shared-memory importer with a padded, offset RGB image. */
    st.src_w = 640;
    st.src_h = 360;
    st.spa_format = SPA_VIDEO_FORMAT_BGRx;
    st.shm = true;
    const unsigned pitch = 640 * 4 + 16;
    struct spa_chunk chunk = {.offset = 32, .stride = pitch, .size = pitch * 360};
    struct spa_data data = {
        .type = SPA_DATA_MemFd, .maxsize = chunk.offset + chunk.size, .chunk = &chunk};
    data.data = calloc(1, data.maxsize);
    assert(data.data);
    struct spa_buffer buf = {.n_datas = 1, .datas = &data};
    struct pw_buffer input = {.buffer = &buf};
    AVFrame *uploaded = NULL;
    data.maxsize--;
    assert(convert_to_nv12(&st, &input, &uploaded) != 0 && !uploaded);
    data.maxsize++;
    chunk.stride = -1;
    assert(convert_to_nv12(&st, &input, &uploaded) != 0 && !uploaded);
    chunk.stride = pitch;
    for (size_t k = chunk.offset + 2; k < data.maxsize; k += 4)
        ((uint8_t *)data.data)[k] = 255;
    assert(convert_to_nv12(&st, &input, &uploaded) == 0 && uploaded);
    assert(abs(st.staging->data[0][0] - 63) <= 2);
    assert(abs(st.staging->data[1][0] - 102) <= 2);
    assert(abs(st.staging->data[1][1] - 240) <= 2);
    av_frame_free(&uploaded);

    int requests[2];
    assert(pipe(requests) == 0);
    int device = open(st.vaapi_device, O_RDWR | O_CLOEXEC);
    assert(device >= 0);
    struct gbm_device *gpu = gbm_create_device(device);
    assert(gpu);
    struct gbm_bo *bo =
        gbm_bo_create(gpu, 640, 360, GBM_FORMAT_XRGB8888, GBM_BO_USE_LINEAR | GBM_BO_USE_RENDERING);
    assert(bo);
    st.modifier = gbm_bo_get_modifier(bo);
    st.va_fourcc = va_fourcc_for_spa(st.spa_format);
    st.drm_fourcc = drm_fourcc_for_spa(st.spa_format);
    struct spa_chunk dma_chunk = {.stride = gbm_bo_get_stride(bo),
                                  .size = gbm_bo_get_stride(bo) * 360};
    struct spa_data dma = {.type = SPA_DATA_DmaBuf, .fd = gbm_bo_get_fd(bo), .chunk = &dma_chunk};
    assert(dma.fd >= 0);
    struct spa_buffer raw = {.n_datas = 1, .datas = &dma};
    struct pw_buffer dmabuf = {.buffer = &raw};
    const uint8_t rates[] = {4, 2, 1, 4};

    for (int i = 0; i < 120; ++i) {
        st.shm = (i % 2) == 0;
        uint32_t stride = pitch;
        void *mapping = NULL;
        uint8_t *pixels =
            st.shm ? (uint8_t *)data.data + chunk.offset
                   : gbm_bo_map(bo, 0, 0, 640, 360, GBM_BO_TRANSFER_WRITE, &stride, &mapping);
        assert(pixels);
        for (int y = 0; y < 360; ++y) {
            uint8_t *row = pixels + y * stride;
            // The first two pictures exercise identical BGRx red on both importers.
            if (i < 2) {
                memset(row, 0, 640 * 4);
                for (int x = 0; x < 640; ++x) row[4 * x + 2] = 255;
                continue;
            }
            memset(row, 32, 640 * 4);
            memset(row + (i * 3 + y / 8) * 4, 218, 32 * 4);
        }
        if (!st.shm) gbm_bo_unmap(bo, mapping);
        if (i != 29) {
            outstanding = st.shm ? &input : &dmabuf;
            st.pending_buf = outstanding;
            st.queued_us = monotonic_us();
        }
        if (i == 0) {
            process_latest_and_encode(&st);
        } else {
            assert(write(requests[1], &rates[i / 30], 1) == 1);
            on_request(&st, requests[0], SPA_IO_IN);
        }
        assert(!outstanding && !st.pending_buf && st.got_first_frame);
        assert(st.frames_encoded == (uint64_t)i + 1);
        assert(st.bitrate == rates[i / 30] * 1000000);
    }
    free(data.data);
    close(requests[0]);
    close(requests[1]);
    close(dma.fd);
    gbm_bo_destroy(bo);
    gbm_device_destroy(gpu);
    close(device);
    cleanup(&st);
    return 0;
}
