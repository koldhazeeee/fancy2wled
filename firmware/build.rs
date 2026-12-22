//! Passes the ESP-IDF build's settings to the compiler and linker.

fn main() {
    embuild::espidf::sysenv::output();
}
