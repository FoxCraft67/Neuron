// The phone app run as a desktop window, while developing (`npm run mobile:dev`).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    neuron_mobile_lib::run()
}
