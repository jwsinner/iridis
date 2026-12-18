//! Bounded term trees decoded from Erlang's external term format (ETF), and the small ETF
//! writer used for request parameters (ADR 0100).
//!
//! A [`TermTree`] is an arena: nodes in one `Vec`, child lists in another, binary and atom
//! text in one byte buffer, atoms interned per tree. Decoding a response allocates a handful
//! of buffers regardless of its size and touches each input byte once. The runtime helper's
//! bounding markers (`{'$iridis', ...}` tuples, ADR 0102) become first-class node kinds while
//! decoding, so consumers never see them as tuples: a cut collection is the collection with
//! an `omitted` count, a long binary is a [`Term::Binary`] whose `total` exceeds its bytes,
//! and so on.
//!
//! Invariants: every [`NodeId`] and [`AtomId`] a tree hands out indexes that tree; decoding
//! never recurses deeper than [`MAX_DECODE_DEPTH`] and never reserves more elements than the
//! remaining input could hold, so garbage input fails with [`DecodeError`] instead of
//! exhausting the stack or memory.

use std::fmt;

/// Deepest nesting the decoder accepts. The helper bounds terms to depth 8 (spec §8.8.2);
/// responses add a few envelope levels.
pub const MAX_DECODE_DEPTH: usize = 128;

const TAG: &[u8] = b"$iridis";

/// Index of a node in a [`TermTree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodeId(pub u32);

/// Index of an interned atom in a [`TermTree`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AtomId(pub u32);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Span {
    start: u32,
    len: u32,
}

impl Span {
    fn range(self) -> std::ops::Range<usize> {
        self.start as usize..(self.start + self.len) as usize
    }
}

/// An Erlang process identifier. `node` resolves through the tree it came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Pid {
    /// Node name atom.
    pub node: AtomId,
    /// Process number.
    pub id: u32,
    /// Serial.
    pub serial: u32,
    /// Node incarnation; distinguishes PIDs of a restarted node with the same name.
    pub creation: u32,
}

/// An Erlang port identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Port {
    /// Node name atom.
    pub node: AtomId,
    /// Port number.
    pub id: u64,
    /// Node incarnation.
    pub creation: u32,
}

/// The type of a term that was replaced by a marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TermKind {
    /// Atom.
    Atom,
    /// Integer.
    Integer,
    /// Float.
    Float,
    /// Binary.
    Binary,
    /// Bitstring that is not a whole number of bytes.
    Bitstring,
    /// List.
    List,
    /// Tuple.
    Tuple,
    /// Map.
    Map,
    /// PID.
    Pid,
    /// Port.
    Port,
    /// Reference.
    Reference,
    /// Fun.
    Fun,
    /// A kind this version does not know.
    Unknown,
}

impl TermKind {
    fn from_name(n: &[u8]) -> TermKind {
        match n {
            b"atom" => TermKind::Atom,
            b"integer" => TermKind::Integer,
            b"float" => TermKind::Float,
            b"binary" => TermKind::Binary,
            b"bitstring" => TermKind::Bitstring,
            b"list" => TermKind::List,
            b"tuple" => TermKind::Tuple,
            b"map" => TermKind::Map,
            b"pid" => TermKind::Pid,
            b"port" => TermKind::Port,
            b"reference" => TermKind::Reference,
            b"fun" => TermKind::Fun,
            _ => TermKind::Unknown,
        }
    }

    /// Lowercase name, as Erlang's type guards spell it.
    pub fn name(self) -> &'static str {
        match self {
            TermKind::Atom => "atom",
            TermKind::Integer => "integer",
            TermKind::Float => "float",
            TermKind::Binary => "binary",
            TermKind::Bitstring => "bitstring",
            TermKind::List => "list",
            TermKind::Tuple => "tuple",
            TermKind::Map => "map",
            TermKind::Pid => "pid",
            TermKind::Port => "port",
            TermKind::Reference => "reference",
            TermKind::Fun => "fun",
            TermKind::Unknown => "term",
        }
    }
}

/// Why a subterm was left out entirely.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CutReason {
    /// Below the depth limit (default 8).
    Depth,
    /// The response byte budget (default 1 MiB) was used up.
    Budget,
}

#[derive(Clone, Copy, Debug)]
enum Node {
    Int(i64),
    BigInt {
        negative: bool,
        magnitude: Span,
    },
    Float(f64),
    Atom(AtomId),
    Binary {
        bytes: Span,
        total: u64,
    },
    Bitstring {
        bytes: Span,
        last_bits: u8,
        total_bits: u64,
    },
    Tuple {
        kids: Span,
        omitted: u64,
    },
    List {
        kids: Span,
        improper: bool,
        omitted: u64,
    },
    Map {
        kids: Span,
        omitted: u64,
    },
    Pid(Pid),
    Port(Port),
    Ref {
        node: AtomId,
        creation: u32,
        words: Span,
    },
    Fun {
        module: AtomId,
        name: AtomId,
        arity: u8,
    },
    Cut {
        reason: CutReason,
        kind: TermKind,
        size: u64,
    },
    BigIntOmitted {
        bytes: u64,
    },
    Masked {
        kind: TermKind,
    },
    MaskedUrl {
        bytes: Span,
    },
}

/// A borrowed view of one node. Collections give their children as node IDs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Term<'a> {
    /// Integer that fits in `i64`.
    Int(i64),
    /// Larger integer: sign and little-endian magnitude bytes.
    BigInt {
        /// Sign.
        negative: bool,
        /// Little-endian magnitude.
        magnitude: &'a [u8],
    },
    /// Float.
    Float(f64),
    /// Atom (text via [`TermTree::atom`]).
    Atom(AtomId),
    /// Binary. `bytes.len() < total` means the helper kept only a prefix (truncated).
    Binary {
        /// The bytes kept.
        bytes: &'a [u8],
        /// Original size in bytes.
        total: u64,
    },
    /// Bitstring whose last byte holds `last_bits` bits (1–8).
    Bitstring {
        /// Bytes kept.
        bytes: &'a [u8],
        /// Significant bits in the last byte.
        last_bits: u8,
        /// Original size in bits.
        total_bits: u64,
    },
    /// Tuple; `omitted` elements were cut after the ones present.
    Tuple {
        /// Elements present.
        elems: &'a [NodeId],
        /// Elements cut.
        omitted: u64,
    },
    /// List; if `improper`, the last ID is the tail, not an element.
    List {
        /// Elements present (plus the tail if improper).
        elems: &'a [NodeId],
        /// Improper list.
        improper: bool,
        /// Elements cut.
        omitted: u64,
    },
    /// Map; `pairs` alternates key, value.
    Map {
        /// Keys and values, interleaved.
        pairs: &'a [NodeId],
        /// Pairs cut.
        omitted: u64,
    },
    /// PID.
    Pid(Pid),
    /// Port.
    Port(Port),
    /// Reference.
    Ref {
        /// Node name atom.
        node: AtomId,
        /// Node incarnation.
        creation: u32,
        /// ID words (big-endian u32s).
        words: &'a [u8],
    },
    /// Fun (its environment is never sent).
    Fun {
        /// Module.
        module: AtomId,
        /// Function name (for anonymous funs, the compiler's generated name).
        name: AtomId,
        /// Arity.
        arity: u8,
    },
    /// Subterm left out.
    Cut {
        /// Why.
        reason: CutReason,
        /// Its type.
        kind: TermKind,
        /// Its element count (1 for leaves).
        size: u64,
    },
    /// Integer whose encoding exceeded the binary limit.
    BigIntOmitted {
        /// Encoded size in bytes.
        bytes: u64,
    },
    /// Value of a secret-named field (spec §8.8.2, G12).
    Masked {
        /// Its type.
        kind: TermKind,
    },
    /// Binary containing a URL whose password was replaced by `*****`.
    MaskedUrl {
        /// The redacted text.
        bytes: &'a [u8],
    },
}

/// Errors decoding ETF.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// Input ended inside a term.
    Eof,
    /// The version byte (131) is missing.
    Version,
    /// A tag this decoder does not support (compressed terms, funs, distribution headers).
    Unsupported(u8),
    /// Nesting deeper than [`MAX_DECODE_DEPTH`].
    TooDeep,
    /// A declared length exceeds the input.
    Length,
    /// Bytes left over after the term.
    Trailing,
    /// The term does not have the shape the protocol expects.
    Shape(&'static str),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::Eof => f.write_str("ETF: unexpected end of input"),
            DecodeError::Version => f.write_str("ETF: missing version byte"),
            DecodeError::Unsupported(t) => write!(f, "ETF: unsupported tag {t}"),
            DecodeError::TooDeep => f.write_str("ETF: nesting too deep"),
            DecodeError::Length => f.write_str("ETF: length exceeds input"),
            DecodeError::Trailing => f.write_str("ETF: trailing bytes"),
            DecodeError::Shape(s) => write!(f, "unexpected response shape: {s}"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// A decoded, bounded term (see the module docs).
#[derive(Clone, Default)]
pub struct TermTree {
    nodes: Vec<Node>,
    kids: Vec<NodeId>,
    bytes: Vec<u8>,
    atoms: Atoms,
    root: u32,
}

impl fmt::Debug for TermTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Never prints contents: state snapshots are not logged (spec §8.8.2).
        f.debug_struct("TermTree")
            .field("nodes", &self.nodes.len())
            .field("bytes", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

impl TermTree {
    /// Decodes one ETF term (with its leading version byte 131).
    pub fn decode(input: &[u8]) -> Result<TermTree, DecodeError> {
        let mut t = TermTree {
            // About one node per 4 input bytes is typical for bounded terms.
            nodes: Vec::with_capacity(input.len() / 4 + 1),
            kids: Vec::with_capacity(input.len() / 4 + 1),
            bytes: Vec::with_capacity(input.len() / 2),
            atoms: Atoms::default(),
            root: 0,
        };
        let mut d = Decoder { input, pos: 0 };
        if d.u8()? != 131 {
            return Err(DecodeError::Version);
        }
        let root = t.term(&mut d, 0, false)?;
        if d.pos != input.len() {
            return Err(DecodeError::Trailing);
        }
        t.root = root.0;
        Ok(t)
    }

    /// The root node.
    pub fn root(&self) -> NodeId {
        NodeId(self.root)
    }

    /// Number of nodes (including markers).
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Text of an atom.
    pub fn atom(&self, a: AtomId) -> &str {
        self.atoms.text(&self.bytes, a)
    }

    /// Number of distinct atoms in the tree; [`AtomId`]s are `0..atom_count()`.
    pub fn atom_count(&self) -> usize {
        self.atoms.spans.len()
    }

    /// Looks up an atom by text without interning; `None` if the tree has no such atom.
    pub fn find_atom(&self, text: &str) -> Option<AtomId> {
        self.atoms.find(&self.bytes, text.as_bytes())
    }

    /// The node `id`.
    pub fn get(&self, id: NodeId) -> Term<'_> {
        let kids = |s: Span| &self.kids[s.range()];
        let bytes = |s: Span| &self.bytes[s.range()];
        match self.nodes[id.0 as usize] {
            Node::Int(i) => Term::Int(i),
            Node::BigInt {
                negative,
                magnitude,
            } => Term::BigInt {
                negative,
                magnitude: bytes(magnitude),
            },
            Node::Float(f) => Term::Float(f),
            Node::Atom(a) => Term::Atom(a),
            Node::Binary { bytes: b, total } => Term::Binary {
                bytes: bytes(b),
                total,
            },
            Node::Bitstring {
                bytes: b,
                last_bits,
                total_bits,
            } => Term::Bitstring {
                bytes: bytes(b),
                last_bits,
                total_bits,
            },
            Node::Tuple { kids: k, omitted } => Term::Tuple {
                elems: kids(k),
                omitted,
            },
            Node::List {
                kids: k,
                improper,
                omitted,
            } => Term::List {
                elems: kids(k),
                improper,
                omitted,
            },
            Node::Map { kids: k, omitted } => Term::Map {
                pairs: kids(k),
                omitted,
            },
            Node::Pid(p) => Term::Pid(p),
            Node::Port(p) => Term::Port(p),
            Node::Ref {
                node,
                creation,
                words,
            } => Term::Ref {
                node,
                creation,
                words: bytes(words),
            },
            Node::Fun {
                module,
                name,
                arity,
            } => Term::Fun {
                module,
                name,
                arity,
            },
            Node::Cut { reason, kind, size } => Term::Cut { reason, kind, size },
            Node::BigIntOmitted { bytes } => Term::BigIntOmitted { bytes },
            Node::Masked { kind } => Term::Masked { kind },
            Node::MaskedUrl { bytes: b } => Term::MaskedUrl { bytes: bytes(b) },
        }
    }

    /// Whether any node reachable from `id` was cut by the helper's bounds.
    pub fn is_truncated(&self, id: NodeId) -> bool {
        self.walk(id, 0, &mut |t| match t {
            Term::Tuple { omitted, .. }
            | Term::List { omitted, .. }
            | Term::Map { omitted, .. } => omitted > 0,
            Term::Binary { bytes, total } => (bytes.len() as u64) < total,
            Term::Bitstring {
                bytes, total_bits, ..
            } => (bytes.len() as u64) * 8 < total_bits,
            Term::Cut { .. } | Term::BigIntOmitted { .. } => true,
            _ => false,
        })
    }

    /// Number of masked values reachable from `id`.
    pub fn masked_count(&self, id: NodeId) -> usize {
        let mut n = 0;
        self.walk(id, 0, &mut |t| {
            if matches!(t, Term::Masked { .. } | Term::MaskedUrl { .. }) {
                n += 1;
            }
            false
        });
        n
    }

    /// Visits `id` and its descendants until `f` returns true; returns whether it did.
    fn walk(&self, id: NodeId, depth: usize, f: &mut impl FnMut(Term<'_>) -> bool) -> bool {
        let t = self.get(id);
        if f(t) || depth > MAX_DECODE_DEPTH {
            return true;
        }
        let kids: &[NodeId] = match t {
            Term::Tuple { elems, .. } | Term::List { elems, .. } => elems,
            Term::Map { pairs, .. } => pairs,
            _ => &[],
        };
        kids.iter().any(|k| self.walk(*k, depth + 1, f))
    }

    /// The atom at `id`, if it is one.
    pub fn as_atom(&self, id: NodeId) -> Option<&str> {
        match self.nodes[id.0 as usize] {
            Node::Atom(a) => Some(self.atom(a)),
            _ => None,
        }
    }

    /// The atom ID at `id`, if it is an atom.
    pub fn as_atom_id(&self, id: NodeId) -> Option<AtomId> {
        match self.nodes[id.0 as usize] {
            Node::Atom(a) => Some(a),
            _ => None,
        }
    }

    /// The integer at `id`, if it is one that fits `i64`.
    pub fn as_int(&self, id: NodeId) -> Option<i64> {
        match self.nodes[id.0 as usize] {
            Node::Int(i) => Some(i),
            _ => None,
        }
    }

    /// The bytes of the binary at `id`, if it is a complete binary.
    pub fn as_binary(&self, id: NodeId) -> Option<&[u8]> {
        match self.get(id) {
            Term::Binary { bytes, total } if bytes.len() as u64 == total => Some(bytes),
            _ => None,
        }
    }

    /// The PID at `id`, if it is one.
    pub fn as_pid(&self, id: NodeId) -> Option<Pid> {
        match self.nodes[id.0 as usize] {
            Node::Pid(p) => Some(p),
            _ => None,
        }
    }

    /// Elements of the tuple at `id` (empty if it is not a tuple).
    pub fn tuple(&self, id: NodeId) -> &[NodeId] {
        match self.get(id) {
            Term::Tuple { elems, .. } => elems,
            _ => &[],
        }
    }

    /// Elements of the list at `id` (empty if it is not a list; the tail of an improper list
    /// is excluded).
    pub fn list(&self, id: NodeId) -> &[NodeId] {
        match self.get(id) {
            Term::List {
                elems, improper, ..
            } => {
                if improper {
                    &elems[..elems.len() - 1]
                } else {
                    elems
                }
            }
            _ => &[],
        }
    }

    /// The value under atom key `key` in the map at `id` (linear scan; envelopes are small).
    pub fn map_get(&self, id: NodeId, key: &str) -> Option<NodeId> {
        let Term::Map { pairs, .. } = self.get(id) else {
            return None;
        };
        pairs
            .as_chunks::<2>()
            .0
            .iter()
            .find(|kv| self.as_atom(kv[0]) == Some(key))
            .map(|kv| kv[1])
    }

    /// Structural equality of `a` in `self` and `b` in `other` (atoms compared by text, maps
    /// as sets of pairs).
    pub fn same(&self, a: NodeId, other: &TermTree, b: NodeId) -> bool {
        self.same_at(a, other, b, 0)
    }

    fn same_at(&self, a: NodeId, other: &TermTree, b: NodeId, depth: usize) -> bool {
        if depth > MAX_DECODE_DEPTH {
            return false;
        }
        let atom_eq = |x: AtomId, y: AtomId| self.atom(x) == other.atom(y);
        let all = |xs: &[NodeId], ys: &[NodeId]| {
            xs.len() == ys.len()
                && xs
                    .iter()
                    .zip(ys)
                    .all(|(x, y)| self.same_at(*x, other, *y, depth + 1))
        };
        match (self.get(a), other.get(b)) {
            (Term::Atom(x), Term::Atom(y)) => atom_eq(x, y),
            (Term::Pid(x), Term::Pid(y)) => {
                atom_eq(x.node, y.node)
                    && (x.id, x.serial, x.creation) == (y.id, y.serial, y.creation)
            }
            (Term::Port(x), Term::Port(y)) => {
                atom_eq(x.node, y.node) && (x.id, x.creation) == (y.id, y.creation)
            }
            (
                Term::Ref {
                    node: n1,
                    creation: c1,
                    words: w1,
                },
                Term::Ref {
                    node: n2,
                    creation: c2,
                    words: w2,
                },
            ) => atom_eq(n1, n2) && c1 == c2 && w1 == w2,
            (
                Term::Fun {
                    module: m1,
                    name: f1,
                    arity: a1,
                },
                Term::Fun {
                    module: m2,
                    name: f2,
                    arity: a2,
                },
            ) => atom_eq(m1, m2) && atom_eq(f1, f2) && a1 == a2,
            (
                Term::Tuple {
                    elems: x,
                    omitted: o1,
                },
                Term::Tuple {
                    elems: y,
                    omitted: o2,
                },
            ) => o1 == o2 && all(x, y),
            (
                Term::List {
                    elems: x,
                    improper: i1,
                    omitted: o1,
                },
                Term::List {
                    elems: y,
                    improper: i2,
                    omitted: o2,
                },
            ) => i1 == i2 && o1 == o2 && all(x, y),
            (
                Term::Map {
                    pairs: x,
                    omitted: o1,
                },
                Term::Map {
                    pairs: y,
                    omitted: o2,
                },
            ) => {
                o1 == o2
                    && x.len() == y.len()
                    && x.as_chunks::<2>().0.iter().all(|kv| {
                        y.as_chunks::<2>().0.iter().any(|kw| {
                            self.same_at(kv[0], other, kw[0], depth + 1)
                                && self.same_at(kv[1], other, kw[1], depth + 1)
                        })
                    })
            }
            (x, y) => x == y,
        }
    }

    // -----------------------------------------------------------------------------------
    // Decoding

    fn push(&mut self, n: Node) -> NodeId {
        let id = NodeId(self.nodes.len() as u32);
        self.nodes.push(n);
        id
    }

    fn push_bytes(&mut self, b: &[u8]) -> Span {
        let start = self.bytes.len() as u32;
        self.bytes.extend_from_slice(b);
        Span {
            start,
            len: b.len() as u32,
        }
    }

    fn term(
        &mut self,
        d: &mut Decoder<'_>,
        depth: usize,
        raw: bool,
    ) -> Result<NodeId, DecodeError> {
        if depth > MAX_DECODE_DEPTH {
            return Err(DecodeError::TooDeep);
        }
        let tag = d.u8()?;
        let node = match tag {
            97 => Node::Int(d.u8()? as i64),
            98 => Node::Int(d.u32()? as i32 as i64),
            70 => Node::Float(f64::from_bits(d.u64()?)),
            118 | 100 => {
                let n = d.u16()? as usize;
                Node::Atom(self.atom_bytes(d.take(n)?, tag == 100))
            }
            119 | 115 => {
                let n = d.u8()? as usize;
                Node::Atom(self.atom_bytes(d.take(n)?, tag == 115))
            }
            104 => {
                let n = d.u8()? as usize;
                return self.tuple_term(d, n, depth, raw);
            }
            105 => {
                let n = d.u32()? as usize;
                return self.tuple_term(d, n, depth, raw);
            }
            106 => Node::List {
                kids: Span::default(),
                improper: false,
                omitted: 0,
            },
            107 => {
                // STRING_EXT: a list of bytes (charlist).
                let n = d.u16()? as usize;
                let s = d.take(n)?;
                let start = self.reserve(n);
                for (i, &c) in s.iter().enumerate() {
                    let id = self.push(Node::Int(c as i64));
                    self.kids[start + i] = id;
                }
                Node::List {
                    kids: Span {
                        start: start as u32,
                        len: n as u32,
                    },
                    improper: false,
                    omitted: 0,
                }
            }
            108 => {
                let n = d.u32()? as usize;
                d.need(n)?;
                let start = self.reserve(n + 1);
                for i in 0..n {
                    let id = self.term(d, depth + 1, false)?;
                    self.kids[start + i] = id;
                }
                let tail = self.term(d, depth + 1, false)?;
                let improper = !matches!(
                    self.nodes[tail.0 as usize],
                    Node::List { kids, .. } if kids.len == 0
                );
                let len = if improper {
                    self.kids[start + n] = tail;
                    n + 1
                } else {
                    // The slot stays unused (children of later nodes follow it).
                    n
                };
                Node::List {
                    kids: Span {
                        start: start as u32,
                        len: len as u32,
                    },
                    improper,
                    omitted: 0,
                }
            }
            109 => {
                let n = d.u32()? as usize;
                let b = d.take(n)?;
                Node::Binary {
                    bytes: self.push_bytes(b),
                    total: n as u64,
                }
            }
            77 => {
                let n = d.u32()? as usize;
                let bits = d.u8()?;
                let b = d.take(n)?;
                Node::Bitstring {
                    bytes: self.push_bytes(b),
                    last_bits: bits,
                    total_bits: (n as u64).saturating_sub(1) * 8 + bits as u64,
                }
            }
            110 | 111 => {
                let n = if tag == 110 {
                    d.u8()? as usize
                } else {
                    d.u32()? as usize
                };
                let negative = d.u8()? != 0;
                let mag = d.take(n)?;
                self.big(negative, mag)
            }
            116 => {
                let n = d.u32()? as usize;
                d.need(n.saturating_mul(2))?;
                let start = self.reserve(2 * n);
                for i in 0..2 * n {
                    let id = self.term(d, depth + 1, false)?;
                    self.kids[start + i] = id;
                }
                Node::Map {
                    kids: Span {
                        start: start as u32,
                        len: (2 * n) as u32,
                    },
                    omitted: 0,
                }
            }
            88 | 103 => {
                let node = self.node_atom(d)?;
                let id = d.u32()?;
                let serial = d.u32()?;
                let creation = if tag == 88 { d.u32()? } else { d.u8()? as u32 };
                Node::Pid(Pid {
                    node,
                    id,
                    serial,
                    creation,
                })
            }
            89 | 120 | 102 => {
                let node = self.node_atom(d)?;
                let id = if tag == 120 {
                    d.u64()?
                } else {
                    d.u32()? as u64
                };
                let creation = if tag == 102 { d.u8()? as u32 } else { d.u32()? };
                Node::Port(Port { node, id, creation })
            }
            90 | 114 => {
                let n = d.u16()? as usize;
                let node = self.node_atom(d)?;
                let creation = if tag == 90 { d.u32()? } else { d.u8()? as u32 };
                let words = d.take(n.saturating_mul(4))?;
                Node::Ref {
                    node,
                    creation,
                    words: self.push_bytes(words),
                }
            }
            t => return Err(DecodeError::Unsupported(t)),
        };
        Ok(self.push(node))
    }

    /// Reserves `n` child slots (filled in as the children decode).
    fn reserve(&mut self, n: usize) -> usize {
        let start = self.kids.len();
        self.kids.resize(start + n, NodeId(0));
        start
    }

    fn node_atom(&mut self, d: &mut Decoder<'_>) -> Result<AtomId, DecodeError> {
        let tag = d.u8()?;
        let n = match tag {
            118 | 100 => d.u16()? as usize,
            119 | 115 => d.u8()? as usize,
            t => return Err(DecodeError::Unsupported(t)),
        };
        let b = d.take(n)?;
        Ok(self.atom_bytes(b, tag == 100 || tag == 115))
    }

    fn atom_bytes(&mut self, b: &[u8], latin1: bool) -> AtomId {
        if latin1 && !b.is_ascii() {
            let s: String = b.iter().map(|&c| c as char).collect();
            return self.atoms.intern(&mut self.bytes, s.as_bytes());
        }
        self.atoms.intern(&mut self.bytes, b)
    }

    fn big(&mut self, negative: bool, mag: &[u8]) -> Node {
        let sig = mag.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        if sig <= 8 {
            let mut v = 0u64;
            for (i, &b) in mag[..sig].iter().enumerate() {
                v |= (b as u64) << (8 * i);
            }
            if !negative && v <= i64::MAX as u64 {
                return Node::Int(v as i64);
            }
            if negative && v <= (i64::MAX as u64) + 1 {
                return Node::Int((v as i128).wrapping_neg() as i64);
            }
        }
        Node::BigInt {
            negative,
            magnitude: self.push_bytes(&mag[..sig]),
        }
    }

    fn tuple_term(
        &mut self,
        d: &mut Decoder<'_>,
        n: usize,
        depth: usize,
        raw: bool,
    ) -> Result<NodeId, DecodeError> {
        d.need(n)?;
        let start = self.reserve(n);
        for i in 0..n {
            // `{'$iridis', escaped, T}`: T is a user tuple starting with '$iridis'; decode it
            // literally.
            let raw_child = i == 2
                && n == 3
                && !raw
                && self.is_tag(self.kids[start])
                && self.atom_is(self.kids[start + 1], b"escaped");
            let id = self.term(d, depth + 1, raw_child)?;
            self.kids[start + i] = id;
        }
        let kids = Span {
            start: start as u32,
            len: n as u32,
        };
        if !raw
            && (3..=5).contains(&n)
            && self.is_tag(self.kids[start])
            && let Some(node) = self.marker(kids)
        {
            return Ok(self.push(node));
        }
        Ok(self.push(Node::Tuple { kids, omitted: 0 }))
    }

    fn is_tag(&self, id: NodeId) -> bool {
        self.atom_is(id, TAG)
    }

    fn atom_is(&self, id: NodeId, text: &[u8]) -> bool {
        self.atom_text(id) == text
    }

    fn atom_text(&self, id: NodeId) -> &[u8] {
        match self.nodes[id.0 as usize] {
            Node::Atom(a) => self.atoms.bytes(&self.bytes, a),
            _ => &[],
        }
    }

    fn count(&self, id: NodeId) -> Option<u64> {
        match self.nodes[id.0 as usize] {
            Node::Int(i) if i >= 0 => Some(i as u64),
            _ => None,
        }
    }

    /// Interprets a `{'$iridis', Type, ...}` marker (ADR 0102); `None` keeps it a tuple.
    fn marker(&self, kids: Span) -> Option<Node> {
        let k = &self.kids[kids.range()];
        let kind = |id: NodeId| TermKind::from_name(self.atom_text(id));
        let node = |id: NodeId| self.nodes[id.0 as usize];
        Some(match (self.atom_text(k[1]), k.len()) {
            (b"more", 5) => {
                let omitted = self.count(k[4])?;
                match node(k[3]) {
                    Node::Tuple { kids, .. } => Node::Tuple { kids, omitted },
                    Node::List { kids, improper, .. } => Node::List {
                        kids,
                        improper,
                        omitted,
                    },
                    Node::Map { kids, .. } => Node::Map { kids, omitted },
                    _ => return None,
                }
            }
            (b"depth", 4) => Node::Cut {
                reason: CutReason::Depth,
                kind: kind(k[2]),
                size: self.count(k[3])?,
            },
            (b"budget", 4) => Node::Cut {
                reason: CutReason::Budget,
                kind: kind(k[2]),
                size: self.count(k[3])?,
            },
            (b"binary", 4) => match node(k[2]) {
                Node::Binary { bytes, .. } => Node::Binary {
                    bytes,
                    total: self.count(k[3])?,
                },
                _ => return None,
            },
            (b"bitstring", 4) => match node(k[2]) {
                Node::Binary { bytes, .. } => Node::Bitstring {
                    bytes,
                    last_bits: 8,
                    total_bits: self.count(k[3])?,
                },
                _ => return None,
            },
            (b"bigint", 3) => Node::BigIntOmitted {
                bytes: self.count(k[2])?,
            },
            (b"fun", 5) => match (node(k[2]), node(k[3])) {
                (Node::Atom(module), Node::Atom(name)) => Node::Fun {
                    module,
                    name,
                    arity: self.count(k[4])?.min(255) as u8,
                },
                _ => return None,
            },
            (b"masked", 3) => Node::Masked { kind: kind(k[2]) },
            (b"masked_url", 3) => match node(k[2]) {
                Node::Binary { bytes, .. } => Node::MaskedUrl { bytes },
                _ => return None,
            },
            (b"escaped", 3) => match node(k[2]) {
                t @ Node::Tuple { .. } => t,
                _ => return None,
            },
            _ => return None,
        })
    }
}

struct Decoder<'a> {
    input: &'a [u8],
    pos: usize,
}

impl<'a> Decoder<'a> {
    /// Fails unless `n` more bytes could follow (each element takes at least one byte).
    fn need(&self, n: usize) -> Result<(), DecodeError> {
        if n > self.input.len() - self.pos {
            Err(DecodeError::Length)
        } else {
            Ok(())
        }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        if n > self.input.len() - self.pos {
            return Err(DecodeError::Eof);
        }
        let s = &self.input[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn u8(&mut self) -> Result<u8, DecodeError> {
        let b = *self.input.get(self.pos).ok_or(DecodeError::Eof)?;
        self.pos += 1;
        Ok(b)
    }

    fn u16(&mut self) -> Result<u16, DecodeError> {
        let s = self.take(2)?;
        Ok(u16::from_be_bytes([s[0], s[1]]))
    }

    fn u32(&mut self) -> Result<u32, DecodeError> {
        let s = self.take(4)?;
        Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn u64(&mut self) -> Result<u64, DecodeError> {
        let s = self.take(8)?;
        let mut b = [0u8; 8];
        b.copy_from_slice(s);
        Ok(u64::from_be_bytes(b))
    }
}

// ---------------------------------------------------------------------------------------
// Atom interning: open addressing over FNV-1a hashes, spans into the tree's byte buffer
// (hot-crate rule: no string-keyed std HashMap; atoms become u32 IDs).

#[derive(Clone, Default)]
struct Atoms {
    spans: Vec<Span>,
    /// Slot = atom index + 1; 0 = empty. Length is a power of two, at most half full.
    slots: Vec<u32>,
}

pub(crate) fn fnv1a(b: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &c in b {
        h ^= c as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

impl Atoms {
    fn bytes<'b>(&self, buf: &'b [u8], a: AtomId) -> &'b [u8] {
        &buf[self.spans[a.0 as usize].range()]
    }

    fn text<'b>(&self, buf: &'b [u8], a: AtomId) -> &'b str {
        // ATOM_UTF8 on the wire, or Latin-1 converted when interned.
        std::str::from_utf8(self.bytes(buf, a)).unwrap_or("?")
    }

    fn find(&self, buf: &[u8], b: &[u8]) -> Option<AtomId> {
        if self.slots.is_empty() {
            return None;
        }
        let mask = self.slots.len() - 1;
        let mut i = fnv1a(b) as usize & mask;
        loop {
            match self.slots[i] {
                0 => return None,
                s => {
                    let a = AtomId(s - 1);
                    if self.bytes(buf, a) == b {
                        return Some(a);
                    }
                }
            }
            i = (i + 1) & mask;
        }
    }

    fn intern(&mut self, buf: &mut Vec<u8>, b: &[u8]) -> AtomId {
        if let Some(a) = self.find(buf, b) {
            return a;
        }
        if (self.spans.len() + 1) * 2 > self.slots.len() {
            self.grow(buf);
        }
        let start = buf.len() as u32;
        buf.extend_from_slice(b);
        let a = AtomId(self.spans.len() as u32);
        self.spans.push(Span {
            start,
            len: b.len() as u32,
        });
        self.place(buf, a);
        a
    }

    fn place(&mut self, buf: &[u8], a: AtomId) {
        let mask = self.slots.len() - 1;
        let mut i = fnv1a(self.bytes(buf, a)) as usize & mask;
        while self.slots[i] != 0 {
            i = (i + 1) & mask;
        }
        self.slots[i] = a.0 + 1;
    }

    fn grow(&mut self, buf: &[u8]) {
        let n = (self.slots.len() * 2).max(64);
        self.slots.clear();
        self.slots.resize(n, 0);
        for i in 0..self.spans.len() {
            self.place(buf, AtomId(i as u32));
        }
    }
}

// ---------------------------------------------------------------------------------------
// Writer for request parameters (host → helper). The helper decodes with
// `binary_to_term(_, [safe])`, so only atoms that already exist in the helper may be used;
// strings always travel as binaries.

/// Minimal ETF writer. Containers take their element count up front.
#[derive(Debug)]
pub struct EtfWriter {
    buf: Vec<u8>,
}

impl Default for EtfWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl EtfWriter {
    /// A writer with the version byte written.
    pub fn new() -> EtfWriter {
        let mut buf = Vec::with_capacity(64);
        buf.push(131);
        EtfWriter { buf }
    }

    /// The encoded bytes.
    pub fn finish(self) -> Vec<u8> {
        self.buf
    }

    /// Starts a map of `pairs` key/value pairs.
    pub fn map(&mut self, pairs: u32) -> &mut Self {
        self.buf.push(116);
        self.buf.extend_from_slice(&pairs.to_be_bytes());
        self
    }

    /// Starts a tuple of `n` elements.
    pub fn tuple(&mut self, n: u8) -> &mut Self {
        self.buf.push(104);
        self.buf.push(n);
        self
    }

    /// Starts a proper list of `n` elements; write [`nil`](Self::nil) after them. For
    /// `n == 0` this writes `[]` and nothing else is needed.
    pub fn list(&mut self, n: u32) -> &mut Self {
        if n == 0 {
            self.buf.push(106);
        } else {
            self.buf.push(108);
            self.buf.extend_from_slice(&n.to_be_bytes());
        }
        self
    }

    /// The empty list (list terminator).
    pub fn nil(&mut self) -> &mut Self {
        self.buf.push(106);
        self
    }

    /// An atom (UTF-8; cut at 255 bytes).
    pub fn atom(&mut self, a: &str) -> &mut Self {
        let b = a.as_bytes();
        let n = b.len().min(255);
        self.buf.push(119);
        self.buf.push(n as u8);
        self.buf.extend_from_slice(&b[..n]);
        self
    }

    /// `true` or `false`.
    pub fn bool(&mut self, v: bool) -> &mut Self {
        self.atom(if v { "true" } else { "false" })
    }

    /// An integer.
    pub fn int(&mut self, v: i64) -> &mut Self {
        if (0..=255).contains(&v) {
            self.buf.push(97);
            self.buf.push(v as u8);
        } else if let Ok(v) = i32::try_from(v) {
            self.buf.push(98);
            self.buf.extend_from_slice(&v.to_be_bytes());
        } else {
            let mag = v.unsigned_abs().to_le_bytes();
            let n = mag.iter().rposition(|&b| b != 0).map_or(1, |i| i + 1);
            self.buf.push(110);
            self.buf.push(n as u8);
            self.buf.push(u8::from(v < 0));
            self.buf.extend_from_slice(&mag[..n]);
        }
        self
    }

    /// A binary.
    pub fn binary(&mut self, b: &[u8]) -> &mut Self {
        self.buf.push(109);
        self.buf.extend_from_slice(&(b.len() as u32).to_be_bytes());
        self.buf.extend_from_slice(b);
        self
    }

    /// A PID on node `node` (NEW_PID_EXT).
    pub fn pid(&mut self, node: &str, id: u32, serial: u32, creation: u32) -> &mut Self {
        self.buf.push(88);
        self.atom(node);
        self.buf.extend_from_slice(&id.to_be_bytes());
        self.buf.extend_from_slice(&serial.to_be_bytes());
        self.buf.extend_from_slice(&creation.to_be_bytes());
        self
    }
}
