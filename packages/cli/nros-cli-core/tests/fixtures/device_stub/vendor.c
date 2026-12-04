/* Issue 3030 -- the source of libvendor.so, the device-stub test library:
 * one symbol of every shape the stub generator handles. Rebuild with
 *
 *   zig cc -target aarch64-linux-musl -shared -fPIC -O1 -s \
 *       -Wl,--version-script=vendor.map -o libvendor.so vendor.c
 *
 * from this directory (zig 0.17.1, `nros setup --tool zig`). */

int vendor_open_v1(int x) { return x; }
int vendor_open_v2(int x) { return x + 1; }
__asm__(".symver vendor_open_v1, vendor_open@VENDOR_1");
__asm__(".symver vendor_open_v2, vendor_open@@VENDOR_2");

__attribute__((weak)) void vendor_hook(void) {}

unsigned char vendor_table[64];

__thread int vendor_tls;

/* An IFUNC, spelled in assembly: zig's musl target refuses the attribute. */
static int vendor_fast_impl(void) { return 1; }
void *vendor_fast_resolve(void) { return (void *)vendor_fast_impl; }
__asm__(".globl vendor_fast\n"
        ".type vendor_fast, %gnu_indirect_function\n"
        ".set vendor_fast, vendor_fast_resolve\n");
