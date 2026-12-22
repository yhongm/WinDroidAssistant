#[derive(Clone, Debug, PartialEq)]
pub enum MirrorInput {
    Touch {
        action: MirrorTouchAction,
        pointer: MirrorPointer,
        x: u32,
        y: u32,
    },
    Scroll {
        x: u32,
        y: u32,
        hscroll: f32,
        vscroll: f32,
    },
    Key {
        pressed: bool,
        keycode: u32,
    },
    Text(String),
    ResetVideo,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MirrorPointer {
    GenericFinger,
    VirtualFinger,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MirrorTouchAction {
    Down,
    Move,
    Up,
    Cancel,
}
