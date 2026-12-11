#define _POSIX_C_SOURCE 200809L
/* The test reads this counter from the compositor's SHM pixels. Both normal
 * and deliberately stale frames travel through the full Optics app pipeline. */
#include <optics/app.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

typedef struct {
    unsigned frame;
    unsigned remaining;
    bool repeat_fourth;
    bool report_decision;
    bool saw_motion_endpoint;
    bool delay_frame_120;
} motion;

static optics_window_event_disposition on_event(optics_window_event *event, void *user) {
    motion *m = user;
    if (event->type == OPTICS_WINDOW_EVENT_POINTER_MOVE && event->pointer.x == 47 &&
        event->pointer.y == 29 && !m->saw_motion_endpoint) {
        m->saw_motion_endpoint = true;
        fputs("pointer burst received\n", stderr);
    }
    if (event->type == OPTICS_WINDOW_EVENT_KEY && event->keyboard.pressed &&
        (event->keyboard.key == 'a' || event->keyboard.key == 'b' || event->keyboard.key == 'c')) {
        m->frame = 0;
        m->repeat_fourth = event->keyboard.key == 'b';
        m->report_decision = event->keyboard.key == 'c';
        m->remaining = m->repeat_fourth ? 8 : 240;
        optics_app_request_frame();
    }
    return OPTICS_WINDOW_EVENT_PASS;
}

static void after_decision(void *user) {
    const motion *m = user;
    fprintf(stderr, "motion decision: recorded=%u\n", m->frame);
}

static void build(optics_ui *ui, const optics_ui_input *input, void *user) {
    (void)ui;
    (void)input;
    motion *m = user;
    if (m->report_decision) {
        m->report_decision = false;
        /* A main-loop post runs after this build's paint/skip decision. */
        if (optics_app_post(after_decision, m) != 0)
            fputs("motion decision: post failed\n", stderr);
    }
    if (m->remaining)
        optics_app_request_frame();
    else
        optics_window_request_frame_skip_render();
}

static void record(optics_gfx_encoder *encoder, float scale, void *user) {
    motion *m = user;
    if (m->remaining) {
        ++m->frame;
        --m->remaining;
        if (m->delay_frame_120 && m->frame == 120)
            nanosleep(&(struct timespec){.tv_nsec = 12000000}, nullptr);
    }
    const unsigned value = m->repeat_fourth && m->frame == 4 ? 3 : m->frame;
    optics_gfx_encoder_scale(encoder, &(optics_gfx_encoder_scale_opts){.sx = scale, .sy = scale});
    /* Eight black/white bits and an always-white registration mark. */
    for (unsigned i = 0; i < 9; ++i) {
        const uint8_t level = (i == 8 || (value & (1u << i))) ? 255 : 0;
        const optics_gfx_geometry cell =
            optics_gfx_geom_rect((optics_gfx_rect){8.0f + 6.0f * i, 8, 6, 8});
        const optics_gfx_brush ink =
            optics_gfx_brush_solid(optics_gfx_color_rgba_premul(level, level, level, 255));
        optics_gfx_encoder_draw_geometry(
            encoder, &(optics_gfx_encoder_draw_geometry_opts){.geom = &cell, .brush = &ink});
    }
}

int main(int argc, char **argv) {
    motion m = {.delay_frame_120 = argc == 2 && strcmp(argv[1], "--delay-frame-120") == 0};
    fprintf(stderr, "pacing libraries: optics-window=%s optics-gfx=%s\n",
            optics_window_version_string(), optics_gfx_version_string());
    return optics_app_run(&(optics_app_opts){
        .title = "Window pacing probe",
        .app_id = "org.tessera.test.window-pace",
        .width = 96,
        .height = 64,
        .dark = true,
        .on_event = on_event,
        .build = build,
        .record = record,
        .user = &m,
    });
}
