// content_type_probe — minimal client for wp_content_type_v1 behavior.
//
// Modes:
//   lifecycle  Map a toplevel, then walk the protocol: set video without a
//              commit (state must stay pending), commit it, give a
//              subsurface the game type, destroy the toplevel's object
//              (back to none at the next commit), make the subsurface's
//              object inert by destroying its surface, and finally create
//              two objects for one surface (already_constructed).
//   invalid    Map a toplevel and send an out-of-range content type.
//
// Each step logs a line and then sleeps before its commit, so a harness that
// stops dispatching on the line can inspect the server's pending state. A
// protocol error is logged as `protocol-error iface=<name> code=<n>`.
//
// Build:
//   wayland-scanner client-header/private-code for xdg-shell and
//   content-type-v1, then
//   gcc -o content_type_probe content_type_probe.c *-protocol.c -lwayland-client

#define _GNU_SOURCE

#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <unistd.h>
#include <wayland-client.h>
#include "content-type-v1-client.h"
#include "xdg-shell-client.h"

static struct wl_display *display;
static struct wl_compositor *compositor;
static struct wl_subcompositor *subcompositor;
static struct wl_shm *shm;
static struct xdg_wm_base *wm_base;
static struct wp_content_type_manager_v1 *content_manager;

static struct wl_surface *surface;
static int configured = 0;

static void log_line(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
static void log_line(const char *fmt, ...) {
    va_list ap;
    va_start(ap, fmt);
    vprintf(fmt, ap);
    va_end(ap);
    fputc('\n', stdout);
    fflush(stdout);
}

static struct wl_buffer *make_buffer(int w, int h) {
    int stride = w * 4;
    int size = stride * h;
    int fd = memfd_create("content-type-probe", 0);
    if (fd < 0 || ftruncate(fd, size) < 0) {
        perror("buffer");
        exit(1);
    }
    uint32_t *pixels = mmap(NULL, size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    for (int i = 0; i < w * h; i++) pixels[i] = 0xff303030;
    munmap(pixels, size);
    struct wl_shm_pool *pool = wl_shm_create_pool(shm, fd, size);
    struct wl_buffer *buffer =
        wl_shm_pool_create_buffer(pool, 0, w, h, stride, WL_SHM_FORMAT_XRGB8888);
    wl_shm_pool_destroy(pool);
    close(fd);
    return buffer;
}

static void report_and_exit(void) {
    const struct wl_interface *iface = NULL;
    uint32_t id = 0;
    int err = wl_display_get_error(display);
    if (err == EPROTO) {
        uint32_t code = wl_display_get_protocol_error(display, &iface, &id);
        log_line("protocol-error iface=%s code=%u", iface ? iface->name : "?", code);
    } else {
        log_line("connection-error errno=%d", err);
    }
    exit(0);
}

static void roundtrip(void) {
    if (wl_display_roundtrip(display) < 0) report_and_exit();
}

static void xdg_configure(void *data, struct xdg_surface *s, uint32_t serial) {
    (void)data;
    xdg_surface_ack_configure(s, serial);
    if (!configured) {
        configured = 1;
        wl_surface_attach(surface, make_buffer(640, 480), 0, 0);
        wl_surface_damage(surface, 0, 0, 640, 480);
        wl_surface_commit(surface);
    }
}

static const struct xdg_surface_listener xdg_listener = {.configure = xdg_configure};

static void toplevel_configure(void *d, struct xdg_toplevel *t, int32_t w, int32_t h,
                               struct wl_array *states) {
    (void)d; (void)t; (void)w; (void)h; (void)states;
}

static void toplevel_close(void *d, struct xdg_toplevel *t) { (void)d; (void)t; }

static const struct xdg_toplevel_listener toplevel_listener = {
    .configure = toplevel_configure,
    .close = toplevel_close,
};

static void wm_ping(void *d, struct xdg_wm_base *w, uint32_t serial) {
    (void)d;
    xdg_wm_base_pong(w, serial);
}

static const struct xdg_wm_base_listener wm_listener = {.ping = wm_ping};

static void registry_add(void *d, struct wl_registry *r, uint32_t id, const char *iface,
                         uint32_t version) {
    (void)d; (void)version;
    if (strcmp(iface, wl_compositor_interface.name) == 0)
        compositor = wl_registry_bind(r, id, &wl_compositor_interface, 4);
    else if (strcmp(iface, wl_subcompositor_interface.name) == 0)
        subcompositor = wl_registry_bind(r, id, &wl_subcompositor_interface, 1);
    else if (strcmp(iface, wl_shm_interface.name) == 0)
        shm = wl_registry_bind(r, id, &wl_shm_interface, 1);
    else if (strcmp(iface, xdg_wm_base_interface.name) == 0) {
        wm_base = wl_registry_bind(r, id, &xdg_wm_base_interface, 1);
        xdg_wm_base_add_listener(wm_base, &wm_listener, NULL);
    } else if (strcmp(iface, wp_content_type_manager_v1_interface.name) == 0)
        content_manager = wl_registry_bind(r, id, &wp_content_type_manager_v1_interface, 1);
}

static void registry_remove(void *d, struct wl_registry *r, uint32_t id) {
    (void)d; (void)r; (void)id;
}

static const struct wl_registry_listener registry_listener = {
    .global = registry_add,
    .global_remove = registry_remove,
};

// Log `marker`, then give the harness time to stop dispatching and inspect
// pending state before the next request reaches the server.
static void checkpoint(const char *marker) {
    log_line("%s", marker);
    sleep(1);
}

static void lifecycle(void) {
    struct wp_content_type_v1 *main_type =
        wp_content_type_manager_v1_get_surface_content_type(content_manager, surface);
    wp_content_type_v1_set_content_type(main_type, WP_CONTENT_TYPE_V1_TYPE_VIDEO);
    roundtrip();
    checkpoint("video-set-uncommitted");
    wl_surface_commit(surface);
    roundtrip();
    checkpoint("video-committed");

    struct wl_surface *child = wl_compositor_create_surface(compositor);
    struct wl_subsurface *sub = wl_subcompositor_get_subsurface(subcompositor, child, surface);
    wl_subsurface_set_desync(sub);
    struct wp_content_type_v1 *child_type =
        wp_content_type_manager_v1_get_surface_content_type(content_manager, child);
    wp_content_type_v1_set_content_type(child_type, WP_CONTENT_TYPE_V1_TYPE_GAME);
    wl_surface_attach(child, make_buffer(64, 64), 0, 0);
    wl_surface_damage(child, 0, 0, 64, 64);
    wl_surface_commit(child);
    wl_surface_commit(surface);
    roundtrip();
    checkpoint("game-subsurface-committed");

    // destroy is "set none" with double-buffering: the next commit applies it.
    wp_content_type_v1_destroy(main_type);
    wl_surface_commit(surface);
    // Destroying the child surface makes its content type object inert;
    // requests on an inert object must be ignored, not crash.
    wl_subsurface_destroy(sub);
    wl_surface_destroy(child);
    wp_content_type_v1_set_content_type(child_type, WP_CONTENT_TYPE_V1_TYPE_PHOTO);
    wp_content_type_v1_destroy(child_type);
    wl_surface_commit(surface);
    roundtrip();
    checkpoint("types-cleared");

    // A surface may get a new object after destroying the old one, but not
    // a second one while the first is alive.
    wp_content_type_manager_v1_get_surface_content_type(content_manager, surface);
    roundtrip();
    log_line("second-object-allowed");
    wp_content_type_manager_v1_get_surface_content_type(content_manager, surface);
    roundtrip();
    log_line("duplicate-not-rejected");
}

static void invalid(void) {
    struct wp_content_type_v1 *type =
        wp_content_type_manager_v1_get_surface_content_type(content_manager, surface);
    wp_content_type_v1_set_content_type(type, 7);
    roundtrip();
    log_line("invalid-not-rejected");
}

int main(int argc, char **argv) {
    if (argc < 2) {
        fprintf(stderr, "usage: content_type_probe lifecycle|invalid\n");
        return 2;
    }
    display = wl_display_connect(NULL);
    if (!display) {
        fprintf(stderr, "cannot connect\n");
        return 1;
    }
    struct wl_registry *registry = wl_display_get_registry(display);
    wl_registry_add_listener(registry, &registry_listener, NULL);
    roundtrip();
    if (!compositor || !subcompositor || !shm || !wm_base || !content_manager) {
        log_line("missing-globals");
        return 1;
    }
    surface = wl_compositor_create_surface(compositor);
    struct xdg_surface *xdg = xdg_wm_base_get_xdg_surface(wm_base, surface);
    xdg_surface_add_listener(xdg, &xdg_listener, NULL);
    struct xdg_toplevel *toplevel = xdg_surface_get_toplevel(xdg);
    xdg_toplevel_add_listener(toplevel, &toplevel_listener, NULL);
    xdg_toplevel_set_title(toplevel, "content-type-probe");
    wl_surface_commit(surface);
    while (!configured) {
        if (wl_display_dispatch(display) < 0) report_and_exit();
    }
    roundtrip();
    checkpoint("toplevel-mapped");

    if (strcmp(argv[1], "lifecycle") == 0) lifecycle();
    else if (strcmp(argv[1], "invalid") == 0) invalid();
    // Stay connected so the harness can finish inspecting.
    while (wl_display_dispatch(display) != -1) {
    }
    report_and_exit();
    return 0;
}
