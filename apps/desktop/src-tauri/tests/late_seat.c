/* A display for late_seat.sh, without a picture. It speaks as much of the Wayland protocol
 * as a GTK window needs to open.
 *
 * late:  It has no seat (mouse and keyboard) at first. The seat comes 1.5 s after the first
 *        program connected. Two seconds after a window was made the mouse enters it, and a
 *        program that hears of it answers by setting the mouse pointer's picture.
 * taken: It has its seat from the start and takes it away two seconds after a window was
 *        made, with a new one right after. Once the window's title says that they were
 *        lost, it asks the window to close, and the program must end.
 *
 * Usage: late_seat <socket name> late|taken      (the socket is in $XDG_RUNTIME_DIR)
 * Exit status: 0 all of that happened, 1 something did not, or no window within a minute.
 */
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>
#include <wayland-server.h>

#include "xdg-shell-server.h"

enum { SEAT_AFTER_MS = 1500, WINDOW_FOR_MS = 2000, ANSWER_WITHIN_MS = 5000, LONGEST_MS = 60000 };

static struct wl_display *display;
static struct wl_global *seat_offer;
static struct wl_resource *window; /* the surface of the program's window */
static struct wl_client *window_client;
static struct wl_resource *pointers[16];
static int taken, pointer_count, has_seat, connected, told, result = 1;

static uint32_t now(void) {
  struct timespec time;
  clock_gettime(CLOCK_MONOTONIC, &time);
  return (uint32_t)(time.tv_sec * 1000 + time.tv_nsec / 1000000);
}

static void say(const char *text) {
  static uint32_t start;
  if (!start) start = now();
  printf("[%6u ms] %s\n", now() - start, text);
  fflush(stdout);
}

static void after(int ms, int (*call)(void *)) {
  struct wl_event_loop *loop = wl_display_get_event_loop(display);
  wl_event_source_timer_update(wl_event_loop_add_timer(loop, call, NULL), ms);
}

/* Requests that need no answer here. */
static void ignore() {}

static void destroy(struct wl_client *client, struct wl_resource *resource) {
  (void)client;
  wl_resource_destroy(resource);
}

static struct wl_resource *make(struct wl_client *client, const struct wl_interface *interface,
                                int version, uint32_t id, const void *requests, void *data) {
  struct wl_resource *resource = wl_resource_create(client, interface, version, id);
  wl_resource_set_implementation(resource, requests, data, NULL);
  return resource;
}

/* The seat. */

static int verdict(void *data) {
  (void)data;
  say(!taken ? "the window did not hear the mouse"
      : told ? "the program did not end"
             : "the window's title does not say that mouse and keyboard were lost");
  wl_display_terminate(display);
  return 0;
}

static int enter(void *data) {
  (void)data;
  say("the mouse enters the window");
  for (int i = 0; window && i < pointer_count; i++) {
    if (wl_resource_get_client(pointers[i]) != wl_resource_get_client(window)) continue;
    wl_pointer_send_enter(pointers[i], wl_display_next_serial(display), window,
                          wl_fixed_from_int(300), wl_fixed_from_int(200));
    if (wl_resource_get_version(pointers[i]) >= 5) wl_pointer_send_frame(pointers[i]);
  }
  after(ANSWER_WITHIN_MS, verdict);
  return 0;
}

static void set_cursor(struct wl_client *client, struct wl_resource *pointer, uint32_t serial,
                       struct wl_resource *surface, int32_t x, int32_t y) {
  (void)client, (void)pointer, (void)serial, (void)surface, (void)x, (void)y;
  say("the window heard the mouse");
  result = 0;
  wl_display_terminate(display);
}
static const struct wl_pointer_interface pointer_requests = {set_cursor, destroy};
static const struct wl_keyboard_interface keyboard_requests = {destroy};

static void get_pointer(struct wl_client *client, struct wl_resource *seat, uint32_t id) {
  int version = wl_resource_get_version(seat);
  struct wl_resource *pointer =
      make(client, &wl_pointer_interface, version, id, &pointer_requests, NULL);
  if (pointer_count < 16) pointers[pointer_count++] = pointer;
}

static void get_keyboard(struct wl_client *client, struct wl_resource *seat, uint32_t id) {
  struct wl_resource *keyboard = make(client, &wl_keyboard_interface, wl_resource_get_version(seat),
                                      id, &keyboard_requests, NULL);
  int none = open("/dev/null", O_RDONLY);
  wl_keyboard_send_keymap(keyboard, WL_KEYBOARD_KEYMAP_FORMAT_NO_KEYMAP, none, 0);
  close(none);
}
static const struct wl_seat_interface seat_requests = {get_pointer, get_keyboard, ignore, destroy};

static void bind_seat(struct wl_client *client, void *data, uint32_t version, uint32_t id) {
  struct wl_resource *seat = make(client, &wl_seat_interface, version, id, &seat_requests, data);
  wl_seat_send_capabilities(seat, WL_SEAT_CAPABILITY_POINTER | WL_SEAT_CAPABILITY_KEYBOARD);
  wl_seat_send_name(seat, "late");
}

static int give_seat(void *data) {
  say("the display gets its mouse and keyboard");
  has_seat = 1;
  seat_offer = wl_global_create(display, &wl_seat_interface, 5, data, bind_seat);
  return 0;
}

static int take_seat(void *data) {
  struct wl_global *old = seat_offer;
  say("the display takes its mouse and keyboard away");
  wl_global_destroy(old);
  give_seat(data);
  after(ANSWER_WITHIN_MS, verdict);
  return 0;
}

static void program_ended(struct wl_listener *listener, void *client) {
  (void)listener, (void)client;
  if (!told) return;
  say("the program ended");
  result = 0;
  wl_display_terminate(display);
}
static struct wl_listener end_listener = {.notify = program_ended};

static void on_connection(struct wl_listener *listener, void *client) {
  (void)listener, (void)client;
  if (connected++) return;
  say("a program connected");
  if (!taken) after(SEAT_AFTER_MS, give_seat);
}

/* Surfaces: a buffer is given back at once, and a frame is done as soon as it is asked for. */

static void attach(struct wl_client *client, struct wl_resource *surface,
                   struct wl_resource *buffer, int32_t x, int32_t y) {
  (void)client, (void)surface, (void)x, (void)y;
  if (buffer) wl_buffer_send_release(buffer);
}

static void frame(struct wl_client *client, struct wl_resource *surface, uint32_t id) {
  (void)surface;
  struct wl_resource *done = wl_resource_create(client, &wl_callback_interface, 1, id);
  wl_callback_send_done(done, now());
  wl_resource_destroy(done);
}
static const struct wl_surface_interface surface_requests = {
    destroy, attach, ignore, frame, ignore, ignore, ignore, ignore, ignore, ignore};
static const struct wl_region_interface region_requests = {destroy, ignore, ignore};

static void surface_gone(struct wl_resource *surface) {
  if (surface == window) window = NULL;
}

static void create_surface(struct wl_client *client, struct wl_resource *compositor, uint32_t id) {
  struct wl_resource *surface =
      wl_resource_create(client, &wl_surface_interface, wl_resource_get_version(compositor), id);
  wl_resource_set_implementation(surface, &surface_requests, NULL, surface_gone);
}

static void create_region(struct wl_client *client, struct wl_resource *compositor, uint32_t id) {
  (void)compositor;
  make(client, &wl_region_interface, 1, id, &region_requests, NULL);
}
static const struct wl_compositor_interface compositor_requests = {create_surface, create_region};

static const struct wl_subsurface_interface subsurface_requests = {destroy, ignore, ignore,
                                                                   ignore,  ignore, ignore};
static void get_subsurface(struct wl_client *client, struct wl_resource *from, uint32_t id,
                           struct wl_resource *surface, struct wl_resource *parent) {
  (void)from, (void)surface, (void)parent;
  make(client, &wl_subsurface_interface, 1, id, &subsurface_requests, NULL);
}
static const struct wl_subcompositor_interface subcompositor_requests = {destroy, get_subsurface};

/* The clipboard, always empty. */

static const struct wl_data_source_interface source_requests = {ignore, destroy, ignore};
static const struct wl_data_device_interface device_requests = {ignore, ignore, destroy};
static void create_source(struct wl_client *client, struct wl_resource *manager, uint32_t id) {
  (void)manager;
  make(client, &wl_data_source_interface, 3, id, &source_requests, NULL);
}
static void get_device(struct wl_client *client, struct wl_resource *manager, uint32_t id,
                       struct wl_resource *seat) {
  (void)manager, (void)seat;
  make(client, &wl_data_device_interface, 3, id, &device_requests, NULL);
}
static const struct wl_data_device_manager_interface manager_requests = {create_source, get_device};

/* Windows. */

static void set_title(struct wl_client *client, struct wl_resource *toplevel,
                      const char *title) {
  (void)client;
  if (!taken || told || !strstr(title, "mouse and keyboard lost")) return;
  say("the window's title says that mouse and keyboard were lost");
  told = 1;
  say("the window is asked to close");
  xdg_toplevel_send_close(toplevel);
}
static const struct xdg_toplevel_interface toplevel_requests = {
    destroy, ignore, set_title, ignore, ignore, ignore, ignore,
    ignore,  ignore, ignore, ignore, ignore, ignore, ignore};
static const struct xdg_popup_interface popup_requests = {destroy, ignore, ignore};
static const struct xdg_positioner_interface positioner_requests = {
    destroy, ignore, ignore, ignore, ignore, ignore, ignore, ignore, ignore, ignore};

static void get_toplevel(struct wl_client *client, struct wl_resource *surface, uint32_t id) {
  struct wl_resource *toplevel =
      make(client, &xdg_toplevel_interface, 1, id, &toplevel_requests, NULL);
  struct wl_array states;
  say(has_seat ? "the window is made, after the mouse and keyboard came"
               : "the window is made, before the mouse and keyboard came");
  if (!window_client) {
    window_client = client;
    wl_client_add_destroy_listener(client, &end_listener);
    after(WINDOW_FOR_MS, taken ? take_seat : enter);
  }
  window = wl_resource_get_user_data(surface);
  wl_array_init(&states);
  xdg_toplevel_send_configure(toplevel, 0, 0, &states);
  xdg_surface_send_configure(surface, wl_display_next_serial(display));
}

static void get_popup(struct wl_client *client, struct wl_resource *surface, uint32_t id,
                      struct wl_resource *parent, struct wl_resource *positioner) {
  (void)parent, (void)positioner;
  struct wl_resource *popup = make(client, &xdg_popup_interface, 1, id, &popup_requests, NULL);
  xdg_popup_send_configure(popup, 0, 0, 100, 100);
  xdg_surface_send_configure(surface, wl_display_next_serial(display));
}
static const struct xdg_surface_interface xdg_surface_requests = {destroy, get_toplevel, get_popup,
                                                                  ignore, ignore};

static void create_positioner(struct wl_client *client, struct wl_resource *base, uint32_t id) {
  (void)base;
  make(client, &xdg_positioner_interface, 1, id, &positioner_requests, NULL);
}
static void get_xdg_surface(struct wl_client *client, struct wl_resource *base, uint32_t id,
                            struct wl_resource *surface) {
  (void)base;
  make(client, &xdg_surface_interface, 1, id, &xdg_surface_requests, surface);
}
static const struct xdg_wm_base_interface base_requests = {destroy, create_positioner,
                                                           get_xdg_surface, ignore};

/* What the display offers from the start. */

#define BIND(name, interface, requests)                                                         \
  static void name(struct wl_client *client, void *data, uint32_t version, uint32_t id) {       \
    make(client, &interface, version, id, &requests, data);                                     \
  }
BIND(bind_compositor, wl_compositor_interface, compositor_requests)
BIND(bind_subcompositor, wl_subcompositor_interface, subcompositor_requests)
BIND(bind_manager, wl_data_device_manager_interface, manager_requests)
BIND(bind_base, xdg_wm_base_interface, base_requests)

static void bind_output(struct wl_client *client, void *data, uint32_t version, uint32_t id) {
  struct wl_resource *output = make(client, &wl_output_interface, version, id, NULL, data);
  wl_output_send_geometry(output, 0, 0, 500, 300, 0, "test", "test", 0);
  wl_output_send_mode(output, WL_OUTPUT_MODE_CURRENT, 1920, 1080, 60000);
  wl_output_send_scale(output, 1);
  wl_output_send_done(output);
}

static int too_long(void *data) {
  (void)data;
  say("a minute is over");
  wl_display_terminate(display);
  return 0;
}

int main(int count, char **arguments) {
  struct wl_listener listener = {.notify = on_connection};
  display = wl_display_create();
  if (count != 3 || !display || wl_display_add_socket(display, arguments[1])) {
    fprintf(stderr, "late_seat: no socket\n");
    return 2;
  }
  taken = !strcmp(arguments[2], "taken");
  wl_display_init_shm(display);
  wl_global_create(display, &wl_compositor_interface, 4, NULL, bind_compositor);
  wl_global_create(display, &wl_subcompositor_interface, 1, NULL, bind_subcompositor);
  wl_global_create(display, &wl_data_device_manager_interface, 3, NULL, bind_manager);
  wl_global_create(display, &wl_output_interface, 2, NULL, bind_output);
  wl_global_create(display, &xdg_wm_base_interface, 1, NULL, bind_base);
  if (taken) give_seat(NULL);
  wl_display_add_client_created_listener(display, &listener);
  after(LONGEST_MS, too_long);
  wl_display_run(display);
  return result;
}
