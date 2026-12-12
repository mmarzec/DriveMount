// SPDX-License-Identifier: GPL-3.0-or-later
fn main() {
    // Link arguments from winfsp-sys do not reach the final binary (spike M0-1).
    winfsp::build::winfsp_link_delayload();
}
