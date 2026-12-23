use crate::PdfData;
use crate::object::Object;
use crate::page::Pages;
use crate::page::cached::CachedPages;
use crate::reader::Reader;
use crate::sync::Arc;
use crate::xref::{XRef, XRefError, fallback, root_xref};

pub use crate::crypto::DecryptionError;
use crate::metadata::Metadata;

/// A PDF file.
pub struct Pdf {
    xref: Arc<XRef>,
    header_version: PdfVersion,
    pages: CachedPages,
    data: PdfData,
}

/// An error that occurred while loading a PDF file.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum LoadPdfError {
    /// An error occurred while processing an encrypted document.
    Decryption(DecryptionError),
    /// The PDF was invalid or could not be parsed due to some other unknown reason.
    Invalid,
}

impl core::fmt::Display for LoadPdfError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Decryption(_) => write!(f, "failed to decrypt PDF"),
            Self::Invalid => write!(f, "invalid PDF"),
        }
    }
}

impl core::error::Error for LoadPdfError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Decryption(e) => Some(e),
            Self::Invalid => None,
        }
    }
}

#[allow(clippy::len_without_is_empty)]
impl Pdf {
    /// Try to read the given PDF file.
    pub fn new(data: impl Into<PdfData>) -> Result<Self, LoadPdfError> {
        Self::new_with_password(data, "")
    }

    /// Try to read the given PDF file with a password.
    pub fn new_with_password(
        data: impl Into<PdfData>,
        password: &str,
    ) -> Result<Self, LoadPdfError> {
        let data = data.into();
        let password = password.as_bytes();
        let version = find_version(data.as_ref()).unwrap_or(PdfVersion::Pdf10);
        let xref = match root_xref(data.clone(), password) {
            Ok(x) => x,
            Err(e) => match e {
                XRefError::Unknown => {
                    fallback(data.clone(), password).ok_or(LoadPdfError::Invalid)?
                }
                XRefError::Encryption(e) => return Err(LoadPdfError::Decryption(e)),
            },
        };
        let xref = Arc::new(xref);

        let pages = CachedPages::new(xref.clone()).ok_or(LoadPdfError::Invalid)?;

        Ok(Self {
            xref,
            header_version: version,
            pages,
            data,
        })
    }

    /// Return the number of objects present in the PDF file.
    pub fn len(&self) -> usize {
        self.xref.len()
    }

    /// Return an iterator over all objects defined in the PDF file.
    pub fn objects(&self) -> impl IntoIterator<Item = Object<'_>> {
        self.xref.objects()
    }

    /// Return the version of the PDF file.
    pub fn version(&self) -> PdfVersion {
        self.xref
            .trailer_data()
            .version
            .unwrap_or(self.header_version)
    }

    /// Return the underlying data of the PDF file.
    pub fn data(&self) -> &PdfData {
        &self.data
    }

    /// Return the pages of the PDF file.
    pub fn pages(&self) -> &Pages<'_> {
        self.pages.get()
    }

    /// Return the xref of the PDF file.
    pub fn xref(&self) -> &XRef {
        &self.xref
    }

    /// Return the metadata in the document information dictionary of the document.
    pub fn metadata(&self) -> &Metadata {
        self.xref.metadata()
    }
}

fn find_version(data: &[u8]) -> Option<PdfVersion> {
    let data = &data[..data.len().min(2000)];
    let mut r = Reader::new(data);

    while r.forward_tag(b"%PDF-").is_none() {
        r.read_byte()?;
    }

    PdfVersion::from_bytes(r.tail()?)
}

/// The version of a PDF document.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PdfVersion {
    /// PDF 1.0.
    Pdf10,
    /// PDF 1.1.
    Pdf11,
    /// PDF 1.2.
    Pdf12,
    /// PDF 1.3.
    Pdf13,
    /// PDF 1.4.
    Pdf14,
    /// PDF 1.5.
    Pdf15,
    /// PDF 1.6.
    Pdf16,
    /// PDF 1.7.
    Pdf17,
    /// PDF 2.0.
    Pdf20,
}

impl PdfVersion {
    pub(crate) fn from_bytes(bytes: &[u8]) -> Option<Self> {
        match bytes.get(..3)? {
            b"1.0" => Some(Self::Pdf10),
            b"1.1" => Some(Self::Pdf11),
            b"1.2" => Some(Self::Pdf12),
            b"1.3" => Some(Self::Pdf13),
            b"1.4" => Some(Self::Pdf14),
            b"1.5" => Some(Self::Pdf15),
            b"1.6" => Some(Self::Pdf16),
            b"1.7" => Some(Self::Pdf17),
            b"2.0" => Some(Self::Pdf20),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::object::{ObjectIdentifier, Stream};
    use crate::pdf::{Pdf, PdfVersion};
    use std::string::String;
    use std::sync::{Arc, Condvar, Mutex};
    use std::thread::ThreadId;
    use std::time::Duration;
    use std::vec::Vec;
    use std::{format, vec};

    #[test]
    fn issue_49() {
        let _ = Pdf::new(Vec::new());
    }

    #[test]
    fn pdf_version_header() {
        let data = std::fs::read("../tests/pdfs/other/version_header.pdf").unwrap();
        let pdf = Pdf::new(data).unwrap();

        assert_eq!(pdf.version(), PdfVersion::Pdf17);
    }

    #[test]
    fn pdf_version_catalog() {
        let data = std::fs::read("../tests/pdfs/other/version_catalog.pdf").unwrap();
        let pdf = Pdf::new(data).unwrap();

        assert_eq!(pdf.version(), PdfVersion::Pdf17);
    }

    #[test]
    fn xref_stream_in_encrypted_pdf() {
        let data = std::fs::read("../tests/pdfs/custom/catalog-in-objstm-aes.pdf").unwrap();
        let pdf = Pdf::new(data).unwrap();
        let stream = pdf
            .xref()
            .get::<Stream<'_>>(ObjectIdentifier::new(13, 0))
            .unwrap();

        assert_eq!(stream.decoded().unwrap().len(), 98);
    }

    /// A PDF of `objects`, each with its number, listed where they are unless `misplaced`.
    fn pdf_of(objects: &[(u32, String)], misplaced: Option<u32>) -> Vec<u8> {
        let mut data = String::from("%PDF-1.7\n");
        let mut places: Vec<(u32, usize)> = vec![];
        for (number, body) in objects {
            if !places.iter().any(|(listed, _)| listed == number) {
                let off = if misplaced == Some(*number) { 3 } else { 0 };
                places.push((*number, data.len() + off));
            }
            data.push_str(&format!("{number} 0 obj\n{body}\nendobj\n"));
        }
        let at = data.len();
        data.push_str("xref\n");
        for (number, place) in &places {
            data.push_str(&format!("{number} 1\n{place:010} 00000 n \n"));
        }
        let size = places.len() + 1;
        data.push_str(&format!(
            "trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{at}\n%%EOF"
        ));
        data.into_bytes()
    }

    fn page(width: u32) -> String {
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} 100] >>")
    }

    fn widths(pdf: &Pdf) -> Vec<f64> {
        pdf.pages().iter().map(|p| p.media_box().width()).collect()
    }

    /// A PDF of `objects` in file order, with a table of `entries`: an object number, and the index
    /// in `objects` it is said to be at, off by some bytes, or its stream and index in that.
    fn pdf_with_streams(objects: &[(u32, String)], entries: &[(u32, Entry)]) -> Vec<u8> {
        let mut data = String::from("%PDF-1.7\n");
        let mut places = vec![];
        for (number, body) in objects {
            places.push(data.len());
            data.push_str(&format!("{number} 0 obj\n{body}\nendobj\n"));
        }
        let at = data.len();
        let (mut index, mut rows) = (String::new(), String::new());
        for (number, entry) in entries {
            index.push_str(&format!("{number} 1 "));
            rows.push_str(&match entry {
                Entry::At(object, off) => format!("01{:08X}0000", places[*object] + off),
                Entry::In(stream, member) => format!("02{stream:08X}{member:04X}"),
            });
        }
        let len = rows.len() + 1;
        data.push_str(&format!(
            "91 0 obj\n<< /Type /XRef /Size 91 /Root 1 0 R /Index [{index}] /W [1 4 2] /Filter /ASCIIHexDecode /Length {len} >>\nstream\n{rows}>\nendstream\nendobj\nstartxref\n{at}\n%%EOF"
        ));
        data.into_bytes()
    }

    enum Entry {
        At(usize, usize),
        In(u32, usize),
    }

    fn object_stream(members: &[(u32, String)], hex: bool, keys: &str) -> String {
        let (mut head, mut body) = (String::new(), String::new());
        for (number, member) in members {
            head.push_str(&format!("{number} {} ", body.len()));
            body.push_str(member);
            body.push(' ');
        }
        let (count, first) = (members.len(), head.len());
        let mut data = head + &body;
        if hex {
            data = data.bytes().map(|b| format!("{b:02X}")).collect::<String>() + ">";
        }
        let length = if keys.contains("/Length") {
            String::new()
        } else {
            format!("/Length {}", data.len())
        };
        format!(
            "<< /Type /ObjStm /N {count} /First {first} {length} {keys} >>\nstream\n{data}\nendstream"
        )
    }

    fn catalog() -> (u32, String) {
        (1, String::from("<< /Type /Catalog /Pages 2 0 R >>"))
    }

    /// Holds back a read off the main thread until another such thread reads too.
    struct Meeting {
        data: Vec<u8>,
        main: ThreadId,
        others: Mutex<Vec<ThreadId>>,
        met: Condvar,
    }

    impl AsRef<[u8]> for Meeting {
        fn as_ref(&self) -> &[u8] {
            let me = std::thread::current().id();
            if me != self.main {
                let mut others = self.others.lock().unwrap();
                if !others.contains(&me) {
                    others.push(me);
                    self.met.notify_all();
                }
                let _ = self
                    .met
                    .wait_timeout_while(others, Duration::from_secs(30), |o| o.len() < 2)
                    .unwrap();
            }
            &self.data
        }
    }

    #[test]
    fn page_entries_are_fetched_side_by_side() {
        let mut objects = vec![
            (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
            (
                2,
                String::from("<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 3 >>"),
            ),
            (
                3,
                String::from("<< /Type /Pages /Kids [4 0 R 5 0 R] /Count 2 >>"),
            ),
        ];
        objects.extend([(4, page(40)), (5, page(50)), (6, page(60))]);
        let data = Arc::new(Meeting {
            data: pdf_of(&objects, None),
            main: std::thread::current().id(),
            others: Mutex::new(vec![]),
            met: Condvar::new(),
        });
        let pdf = Pdf::new(data.clone()).unwrap();
        assert!(data.others.lock().unwrap().len() >= 2);
        assert_eq!(widths(&pdf), [40.0, 50.0, 60.0]);
    }

    #[test]
    fn a_misplaced_page_does_not_change_the_ones_before_it() {
        let data = pdf_of(
            &[
                (1, String::from("<< /Type /Catalog /Pages 2 0 R >>")),
                (
                    2,
                    String::from("<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>"),
                ),
                (3, page(30)),
                (4, page(40)),
                (3, page(35)),
            ],
            Some(4),
        );
        for _ in 0..50 {
            assert_eq!(widths(&Pdf::new(data.clone()).unwrap()), [30.0, 40.0]);
        }
    }

    #[test]
    fn a_stream_whose_filter_is_misplaced_still_gives_its_pages() {
        let data = pdf_with_streams(
            &[
                catalog(),
                (2, String::from("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")),
                (5, String::from("/ASCIIHexDecode")),
                (10, object_stream(&[(3, page(30))], true, "/Filter 5 0 R")),
            ],
            &[
                (1, Entry::At(0, 0)),
                (2, Entry::At(1, 0)),
                (3, Entry::In(10, 0)),
                (5, Entry::At(2, 3)),
                (10, Entry::At(3, 0)),
            ],
        );
        assert_eq!(widths(&Pdf::new(data).unwrap()), [30.0]);
    }

    #[test]
    fn a_stream_whose_length_is_misplaced_still_gives_its_pages() {
        let member = String::from("<< /Type /Page /MediaBox [0 0 30 100] /X (endstream) >>");
        let stream = object_stream(&[(3, member.clone())], false, "/Length 5 0 R");
        let length = "3 0 ".len() + member.len() + 1;
        let data = pdf_with_streams(
            &[
                catalog(),
                (2, String::from("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")),
                (5, format!("{length}")),
                (10, stream),
            ],
            &[
                (1, Entry::At(0, 0)),
                (2, Entry::At(1, 0)),
                (3, Entry::In(10, 0)),
                (5, Entry::At(2, 3)),
                (10, Entry::At(3, 0)),
            ],
        );
        assert_eq!(widths(&Pdf::new(data).unwrap()), [30.0]);
    }

    #[test]
    fn a_stream_read_before_the_repair_does_not_outlive_it() {
        let data = pdf_with_streams(
            &[
                catalog(),
                (
                    2,
                    String::from("<< /Type /Pages /Kids [3 0 R 4 0 R 6 0 R] /Count 3 >>"),
                ),
                (3, page(30)),
                (
                    10,
                    object_stream(&[(6, page(60)), (4, page(40))], false, ""),
                ),
                (
                    10,
                    object_stream(
                        &[(4, page(44)), (7, String::from("null")), (6, page(66))],
                        false,
                        "",
                    ),
                ),
            ],
            &[
                (1, Entry::At(0, 0)),
                (2, Entry::At(1, 0)),
                (3, Entry::At(2, 3)),
                (4, Entry::In(10, 1)),
                (6, Entry::In(10, 0)),
                (10, Entry::At(3, 0)),
            ],
        );
        assert_eq!(widths(&Pdf::new(data).unwrap()), [30.0, 44.0, 66.0]);
    }

    #[test]
    fn a_previous_table_past_the_end_is_ignored() {
        let mut data = pdf_of(
            &[
                catalog(),
                (2, String::from("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")),
                (3, page(30)),
                (3, page(99)),
            ],
            None,
        );
        let at = data.windows(5).rposition(|w| w == b"/Root").unwrap();
        data.splice(at..at, *b"/Prev 4294967295 ");
        assert_eq!(widths(&Pdf::new(data).unwrap()), [30.0]);
    }

    #[test]
    fn each_object_stream_is_decoded_once_to_fetch_the_pages() {
        const PAGES: u32 = 64;
        let member = |n: u32| {
            let page = format!("<< /Type /Page /MediaBox [0 0 {n} 100] /Resources 80 0 R >>");
            (n, page)
        };
        let kids: String = (11..11 + PAGES).map(|n| format!("{n} 0 R ")).collect();
        let halves = [11..11 + PAGES / 2, 11 + PAGES / 2..11 + PAGES];
        let streams = halves
            .clone()
            .map(|half| object_stream(&half.map(member).collect::<Vec<_>>(), true, HEX));
        let resources = (80, String::from("<< /Font << >> >>"));
        let [first, second] = streams;
        let data = pdf_with_streams(
            &[
                catalog(),
                (
                    2,
                    format!("<< /Type /Pages /Kids [{kids}] /Count {PAGES} >>"),
                ),
                (3, first),
                (4, second),
                (5, object_stream(&[resources], true, HEX)),
            ],
            &(1..6)
                .map(|n| (n, Entry::At(n as usize - 1, 0)))
                .chain(halves.into_iter().zip([3, 4]).flat_map(|(half, stream)| {
                    half.enumerate()
                        .map(move |(i, n)| (n, Entry::In(stream, i)))
                }))
                .chain([(80, Entry::In(5, 0))])
                .collect::<Vec<_>>(),
        );
        let pdf = Pdf::new(data).unwrap();
        assert_eq!(pdf.pages().len(), PAGES as usize);
        for _ in 0..50 {
            let work = crate::page::fetch_work(pdf.xref());
            assert_eq!((work.fetched, work.decoded), (PAGES as usize, 3));
        }
    }

    const HEX: &str = "/Filter /ASCIIHexDecode";

    #[test]
    fn kids_shared_by_many_nodes_are_listed_once() {
        const NODES: usize = 300;
        let kids: String = (0..=NODES).map(|n| format!("{} 0 R ", n + 9)).collect();
        let mut objects = vec![
            catalog(),
            (2, String::from("<< /Type /Pages /Kids 3 0 R >>")),
            (3, format!("[{kids}]")),
            (9, page(90)),
        ];
        objects.extend(
            (0..NODES as u32).map(|n| (n + 10, String::from("<< /Type /Pages /Kids 3 0 R >>"))),
        );
        let pdf = Pdf::new(pdf_of(&objects, None)).unwrap();
        assert_eq!(widths(&pdf), [90.0]);
        assert_eq!(crate::page::fetch_work(pdf.xref()).listed, NODES + 1);
    }

    #[test]
    fn the_root_of_the_pages_is_not_repaired_before_it_is_read() {
        let root = "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox 5 0 R /Rotate 6 0 R >>";
        let data = pdf_of(
            &[
                catalog(),
                (2, String::from(root)),
                (3, String::from("<< /Type /Page /Parent 2 0 R >>")),
                (5, String::from("[0 0 50 100]")),
                (6, String::from("0")),
                (5, String::from("[0 0 99 100]")),
            ],
            Some(6),
        );
        assert_eq!(widths(&Pdf::new(data).unwrap()), [50.0]);
    }

    #[test]
    fn a_node_in_a_stream_that_is_being_decoded_is_fetched_all_the_same() {
        const BESIDE: usize = 40;
        const BELOW: usize = 50;
        let beside: String = (0..BESIDE).map(|n| format!("{} 0 R ", 100 + n)).collect();
        let below: String = (0..BELOW).map(|n| format!("{} 0 R ", 200 + n)).collect();
        let padding = " ".repeat(200_000);
        let stream = object_stream(
            &[
                (80, String::from("<< /Font << >> >>")),
                (81, format!("<< /Type /Pages /Kids [{below}] >>{padding}")),
            ],
            true,
            HEX,
        );
        let mut objects = vec![
            catalog(),
            (2, format!("<< /Type /Pages /Kids [{beside} 81 0 R] >>")),
            (5, stream),
        ];
        let with_resources = "<< /Type /Page /Resources 80 0 R >>";
        objects.extend((0..BESIDE).map(|n| (100 + n as u32, String::from(with_resources))));
        objects.extend((0..BELOW).map(|n| (200 + n as u32, page(20))));
        let mut entries: Vec<_> = objects
            .iter()
            .enumerate()
            .map(|(at, (number, _))| (*number, Entry::At(at, 0)))
            .collect();
        entries.extend([(80, Entry::In(5, 0)), (81, Entry::In(5, 1))]);
        let pdf = Pdf::new(pdf_with_streams(&objects, &entries)).unwrap();
        for _ in 0..50 {
            let work = crate::page::fetch_work(pdf.xref());
            assert_eq!((work.fetched, work.decoded), (BESIDE + 1 + BELOW, 1));
        }
    }
}
