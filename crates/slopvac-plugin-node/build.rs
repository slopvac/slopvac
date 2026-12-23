//! Sets the link arguments a Node-API addon needs, such as `-undefined dynamic_lookup` on
//! macOS, where the runtime provides the `napi_*` symbols at load time.

fn main() {
    napi_build::setup();
}
