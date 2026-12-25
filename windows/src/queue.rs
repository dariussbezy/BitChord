//! What plays, in which order.

use crate::model::Song;
use crate::store::Repeat;

#[derive(Clone, Debug, Default)]
pub struct Queue {
    pub songs: Vec<Song>,
    pub index: usize,
    /// How many songs right after the current one the listener asked for by
    /// hand; "Play Next" and "Add to Queue" keep their order in here.
    pub chosen: usize,
    /// The order before shuffling, by id, to go back to.
    unshuffled: Option<Vec<String>>,
}

/// A small generator: shuffling needs no more, and seeds make it testable.
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Self {
        Self(seed | 1)
    }

    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit.max(1) as u64) as usize
    }

    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        for last in (1..items.len()).rev() {
            items.swap(last, self.below(last + 1));
        }
    }
}

impl Queue {
    pub fn start(songs: Vec<Song>, index: usize, shuffle: Option<&mut Dice>) -> Self {
        let mut queue = Self { index: index.min(songs.len().saturating_sub(1)), songs, ..Self::default() };
        if let Some(dice) = shuffle {
            queue.shuffle(dice);
        }
        queue
    }

    pub fn current(&self) -> Option<&Song> {
        self.songs.get(self.index)
    }

    pub fn upcoming(&self) -> &[Song] {
        self.songs.get(self.index + 1..).unwrap_or_default()
    }

    /// Where playback goes when this song ends by itself.
    pub fn after(&self, repeat: Repeat) -> Option<usize> {
        match repeat {
            Repeat::One if !self.songs.is_empty() => Some(self.index),
            _ => self.following(repeat),
        }
    }

    /// Where the Next button goes; repeating one song does not hold it.
    pub fn following(&self, repeat: Repeat) -> Option<usize> {
        if self.index + 1 < self.songs.len() {
            return Some(self.index + 1);
        }
        (repeat != Repeat::Off && !self.songs.is_empty()).then_some(0)
    }

    pub fn go(&mut self, index: usize) {
        self.chosen = match index.checked_sub(self.index) {
            Some(steps) => self.chosen.saturating_sub(steps),
            None => 0,
        };
        self.index = index;
    }

    pub fn play_next(&mut self, songs: Vec<Song>) {
        let at = (self.index + 1).min(self.songs.len());
        self.chosen += songs.len();
        self.songs.splice(at..at, songs);
    }

    pub fn add(&mut self, songs: Vec<Song>) {
        let at = (self.index + 1 + self.chosen).min(self.songs.len());
        self.chosen += songs.len();
        self.songs.splice(at..at, songs);
    }

    /// Songs Autoplay found, without the ones already here.
    pub fn extend(&mut self, songs: Vec<Song>) -> usize {
        let before = self.songs.len();
        for mut song in songs {
            if !self.songs.iter().any(|s| s.id == song.id) {
                song.autoplay = true;
                self.songs.push(song);
            }
        }
        self.songs.len() - before
    }

    /// Removes a song that is not playing.
    pub fn remove(&mut self, at: usize) -> bool {
        if at >= self.songs.len() || at == self.index {
            return false;
        }
        self.songs.remove(at);
        if at < self.index {
            self.index -= 1;
        } else if at <= self.index + self.chosen {
            self.chosen -= 1;
        }
        true
    }

    /// Moves an upcoming song within what is still to come.
    pub fn shift(&mut self, from: usize, to: usize) -> bool {
        let first = self.index + 1;
        if from < first || from >= self.songs.len() {
            return false;
        }
        let to = to.clamp(first, self.songs.len() - 1);
        let song = self.songs.remove(from);
        self.songs.insert(to, song);
        from != to
    }

    pub fn clear_upcoming(&mut self) {
        self.songs.truncate(self.index + 1);
        self.chosen = 0;
    }

    pub fn drop_autoplay(&mut self) {
        let index = self.index;
        let mut at = 0;
        self.songs.retain(|s| {
            at += 1;
            at - 1 <= index || !s.autoplay
        });
    }

    /// Shuffles everything after what the listener queued by hand. The playing
    /// song moves to the front, so the whole list is still to come.
    pub fn shuffle(&mut self, dice: &mut Dice) {
        if self.songs.is_empty() {
            return;
        }
        self.unshuffled = Some(self.songs.iter().map(|s| s.id.clone()).collect());
        let hand = self.index + 1..(self.index + 1 + self.chosen).min(self.songs.len());
        let chosen: Vec<Song> = self.songs.drain(hand).collect();
        let current = self.songs.remove(self.index);
        dice.shuffle(&mut self.songs);
        self.songs.splice(0..0, std::iter::once(current).chain(chosen));
        self.index = 0;
    }

    pub fn unshuffle(&mut self) {
        let Some(order) = self.unshuffled.take() else { return };
        let Some(current) = self.current().map(|s| s.id.clone()) else { return };
        let place = |song: &Song| order.iter().position(|id| *id == song.id).unwrap_or(usize::MAX);
        self.songs.sort_by_key(place);
        self.index = self.songs.iter().position(|s| s.id == current).unwrap_or(0);
        self.chosen = 0;
    }

    /// Reorders what is still to come; `order` lists positions within it.
    pub fn arrange(&mut self, order: &[usize]) {
        let first = self.index + 1;
        let upcoming = self.songs.split_off(first.min(self.songs.len()));
        let mut left: Vec<Option<Song>> = upcoming.into_iter().map(Some).collect();
        for &at in order {
            self.songs.extend(left.get_mut(at).and_then(Option::take));
        }
        self.songs.extend(left.into_iter().flatten());
        self.chosen = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn songs(ids: &str) -> Vec<Song> {
        ids.chars().map(|c| Song { id: c.to_string(), ..Song::default() }).collect()
    }

    fn ids(queue: &Queue) -> String {
        queue.songs.iter().map(|s| s.id.as_str()).collect()
    }

    #[test]
    fn next_and_repeat() {
        let mut q = Queue::start(songs("abc"), 2, None);
        assert_eq!(q.after(Repeat::Off), None);
        assert_eq!(q.after(Repeat::All), Some(0));
        assert_eq!(q.after(Repeat::One), Some(2));
        assert_eq!(q.following(Repeat::One), Some(0));
        q.go(0);
        assert_eq!(q.following(Repeat::Off), Some(1));
    }

    #[test]
    fn songs_queued_by_hand_keep_their_order() {
        let mut q = Queue::start(songs("abc"), 0, None);
        q.add(songs("x"));
        q.add(songs("y"));
        q.play_next(songs("n"));
        assert_eq!(ids(&q), "anxybc");
        q.go(1);
        q.add(songs("z"));
        assert_eq!(ids(&q), "anxyzbc");
        assert!(q.remove(2));
        q.add(songs("w"));
        assert_eq!(ids(&q), "anyzwbc");
    }

    #[test]
    fn removing_and_moving_never_touch_the_playing_song() {
        let mut q = Queue::start(songs("abcde"), 2, None);
        assert!(!q.remove(2));
        assert!(q.remove(0));
        assert_eq!((q.index, q.current().unwrap().id.as_str()), (1, "c"));
        assert!(q.shift(3, 0));
        assert_eq!(ids(&q), "bced");
        assert!(!q.shift(0, 3));
    }

    #[test]
    fn shuffle_goes_back() {
        let mut dice = Dice::new(42);
        let mut q = Queue::start(songs("abcdefgh"), 3, Some(&mut dice));
        assert_eq!((q.index, q.current().unwrap().id.as_str()), (0, "d"));
        assert_ne!(ids(&q), "dabcefgh");
        assert_eq!(q.songs.len(), 8);
        q.unshuffle();
        assert_eq!((ids(&q).as_str(), q.index), ("abcdefgh", 3));
    }

    #[test]
    fn autoplay_adds_only_new_songs_and_leaves_clean() {
        let mut q = Queue::start(songs("ab"), 0, None);
        assert_eq!(q.extend(songs("bcd")), 2);
        q.drop_autoplay();
        assert_eq!(ids(&q), "ab");
    }

    #[test]
    fn arranging_keeps_every_song() {
        let mut q = Queue::start(songs("abcd"), 0, None);
        q.arrange(&[2, 0]);
        assert_eq!(ids(&q), "adbc");
    }
}
