//! Telnet negotiation filter: strips IAC sequences from received bytes and refuses every
//! option, so a telnet server talks plain text to the playground.

const SE: u8 = 240;
const SB: u8 = 250;
const WILL: u8 = 251;
const WONT: u8 = 252;
const DO: u8 = 253;
const DONT: u8 = 254;
const IAC: u8 = 255;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum State {
    #[default]
    Data,
    /// After IAC.
    Iac,
    /// After IAC and WILL, WONT, DO or DONT: the option byte comes next.
    Option(u8),
    /// Inside a subnegotiation.
    Sub,
    /// IAC inside a subnegotiation.
    SubIac,
}

/// Strips telnet IAC negotiation from received bytes and produces the replies that refuse
/// every option (DO x -> WONT x, WILL x -> DONT x; DONT/WONT get no reply; subnegotiation
/// SB..SE dropped; IAC IAC -> one 0xFF data byte). Handles sequences split across reads.
#[derive(Debug, Default)]
pub struct TelnetFilter {
    state: State,
}

impl TelnetFilter {
    /// Feeds received bytes; returns the data to show and the replies to send back.
    pub fn feed(&mut self, input: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let mut data = Vec::with_capacity(input.len());
        let mut replies = Vec::new();
        for &b in input {
            self.state = match (self.state, b) {
                (State::Data, IAC) => State::Iac,
                (State::Data, b) => {
                    data.push(b);
                    State::Data
                }
                (State::Iac, IAC) => {
                    data.push(IAC);
                    State::Data
                }
                (State::Iac, WILL | WONT | DO | DONT) => State::Option(b),
                (State::Iac, SB) => State::Sub,
                // Other commands (NOP, GA, ...) carry no data.
                (State::Iac, _) => State::Data,
                (State::Option(verb), option) => {
                    match verb {
                        DO => replies.extend_from_slice(&[IAC, WONT, option]),
                        WILL => replies.extend_from_slice(&[IAC, DONT, option]),
                        _ => {}
                    }
                    State::Data
                }
                (State::Sub, IAC) => State::SubIac,
                (State::Sub, _) => State::Sub,
                (State::SubIac, SE) => State::Data,
                (State::SubIac, _) => State::Sub,
            };
        }
        (data, replies)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_data_passes() {
        let mut f = TelnetFilter::default();
        assert_eq!(f.feed(b"login: "), (b"login: ".to_vec(), vec![]));
    }

    #[test]
    fn refuses_options() {
        let mut f = TelnetFilter::default();
        let input = [
            b'a', IAC, DO, 24, IAC, WILL, 1, IAC, DONT, 5, IAC, WONT, 6, b'b',
        ];
        let (data, replies) = f.feed(&input);
        assert_eq!(data, b"ab");
        assert_eq!(replies, vec![IAC, WONT, 24, IAC, DONT, 1]);
    }

    #[test]
    fn escaped_iac_and_commands() {
        let mut f = TelnetFilter::default();
        let (data, replies) = f.feed(&[1, IAC, IAC, 2, IAC, 241, 3, IAC, 249]);
        assert_eq!(data, vec![1, IAC, 2, 3]);
        assert!(replies.is_empty());
    }

    #[test]
    fn drops_subnegotiation() {
        let mut f = TelnetFilter::default();
        let input = [b'x', IAC, SB, 24, 1, IAC, IAC, 7, IAC, SE, b'y'];
        assert_eq!(f.feed(&input), (b"xy".to_vec(), vec![]));
    }

    #[test]
    fn split_across_reads() {
        let input = [
            b'a', IAC, DO, 31, b'b', IAC, IAC, IAC, SB, 1, 2, IAC, SE, b'c', IAC, WILL, 3,
        ];
        // Every split point, and byte by byte, gives the same result as one read.
        let whole = TelnetFilter::default().feed(&input);
        assert_eq!(whole.0, vec![b'a', b'b', IAC, b'c']);
        assert_eq!(whole.1, vec![IAC, WONT, 31, IAC, DONT, 3]);
        for cut in 0..=input.len() {
            let mut f = TelnetFilter::default();
            let (mut d, mut r) = f.feed(&input[..cut]);
            let (d2, r2) = f.feed(&input[cut..]);
            d.extend(d2);
            r.extend(r2);
            assert_eq!((d, r), whole, "split at {cut}");
        }
        let mut f = TelnetFilter::default();
        let (mut d, mut r) = (Vec::new(), Vec::new());
        for b in input {
            let (d2, r2) = f.feed(&[b]);
            d.extend(d2);
            r.extend(r2);
        }
        assert_eq!((d, r), whole);
    }
}
