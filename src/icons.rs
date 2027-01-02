//! The icons in `assets/icons`.

use freya::prelude::Bytes;

macro_rules! icons {
    ($($name:ident)*) => {
        $(pub fn $name() -> Bytes {
            Bytes::from_static(include_bytes!(concat!(
                "../assets/icons/",
                stringify!($name),
                ".svg"
            )))
        })*
    };
}

icons! {
    add
    add_circle
    ads
    back
    check
    check_all
    circle
    clock
    close
    done
    download
    enqueue
    episodes
    eye
    eye_off
    filters
    grip
    inbox
    info
    next
    pause
    play
    podcast
    queue
    queued
    refresh
    remove
    rss
    search
    select
    settings
    skip_ahead
    skip_back
    sort
    star
    star_off
    stream
    to_end
    to_top
    trash
    tune
    undo
    unqueue
    warning
}
