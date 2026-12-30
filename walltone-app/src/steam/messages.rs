//! What is said to Steam, and what it answers. Only the parts that are used here:
//! Steam ignores what is missing, and so does reading what is not listed.

use prost::Message;

/// What a message is about.
pub mod kind {
    /// Several messages in one.
    pub const MULTI: u32 = 1;
    pub const ANSWER: u32 = 147;
    pub const CALL: u32 = 151;
    pub const HEARTBEAT: u32 = 703;
    pub const LOG_OFF: u32 = 706;
    pub const LOGGED_ON: u32 = 751;
    pub const LOGGED_OFF: u32 = 757;
    pub const LOG_ON: u32 = 5514;
    /// For the key that the files of an app are encrypted with.
    pub const GET_KEY: u32 = 5438;
    pub const KEY: u32 = 5439;
    pub const HELLO: u32 = 9805;
}

/// The version of all this.
pub const PROTOCOL: u32 = 65580;

#[derive(Clone, PartialEq, Message)]
pub struct Header {
    #[prost(fixed64, tag = "1")]
    pub steam_id: u64,
    #[prost(int32, tag = "2")]
    pub session: i32,
    /// Chosen by who asks.
    #[prost(fixed64, tag = "10")]
    pub job: u64,
    /// The job that this answers.
    #[prost(fixed64, tag = "11")]
    pub answers: u64,
    #[prost(string, tag = "12")]
    pub method: String,
    /// Whether it worked, 1 being the only good one.
    #[prost(int32, optional, tag = "13")]
    pub result: Option<i32>,
    #[prost(string, tag = "14")]
    pub error: String,
    /// The world outside of China.
    #[prost(uint32, tag = "32")]
    pub realm: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct Multi {
    /// Not zero if it is compressed.
    #[prost(uint32, tag = "1")]
    pub unpacked: u32,
    #[prost(bytes = "vec", tag = "2")]
    pub body: Vec<u8>,
}

#[derive(Clone, PartialEq, Message)]
pub struct Hello {
    #[prost(uint32, tag = "1")]
    pub protocol: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct LogOn {
    #[prost(uint32, tag = "1")]
    pub protocol: u32,
    #[prost(uint32, tag = "5")]
    pub version: u32,
    #[prost(uint32, tag = "7")]
    pub system: u32,
    /// Whether the token stays good afterwards.
    #[prost(bool, tag = "8")]
    pub remember: bool,
    /// Tells apart those who use the same account behind the same address.
    #[prost(message, optional, tag = "11")]
    pub place: Option<Place>,
    #[prost(string, tag = "50")]
    pub account: String,
    #[prost(string, tag = "80")]
    pub guest: String,
    #[prost(string, tag = "108")]
    pub token: String,
}

#[derive(Clone, PartialEq, Message)]
pub struct Place {
    #[prost(fixed32, optional, tag = "1")]
    pub number: Option<u32>,
}

#[derive(Clone, PartialEq, Message)]
pub struct LoggedOn {
    #[prost(int32, optional, tag = "1")]
    pub result: Option<i32>,
}

// ---- logging in ---------------------------------------------------------

/// `Authentication.BeginAuthSessionViaQR`
#[derive(Clone, PartialEq, Message)]
pub struct BeginLogin {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(int32, tag = "2")]
    pub platform: i32,
    #[prost(message, optional, tag = "3")]
    pub device: Option<Device>,
    #[prost(string, tag = "4")]
    pub website: String,
}

#[derive(Clone, PartialEq, Message)]
pub struct Device {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(int32, tag = "2")]
    pub platform: i32,
    #[prost(int32, tag = "3")]
    pub system: i32,
}

#[derive(Clone, PartialEq, Message)]
pub struct LoginBegun {
    #[prost(uint64, tag = "1")]
    pub client: u64,
    /// An address for the phone.
    #[prost(string, tag = "2")]
    pub code: String,
    #[prost(bytes = "vec", tag = "3")]
    pub request: Vec<u8>,
    /// Seconds between questions.
    #[prost(float, tag = "4")]
    pub interval: f32,
}

/// `Authentication.PollAuthSessionStatus`
#[derive(Clone, PartialEq, Message)]
pub struct PollLogin {
    #[prost(uint64, tag = "1")]
    pub client: u64,
    #[prost(bytes = "vec", tag = "2")]
    pub request: Vec<u8>,
}

/// Empty for as long as nothing happens.
#[derive(Clone, PartialEq, Message)]
pub struct LoginStatus {
    #[prost(uint64, tag = "1")]
    pub client: u64,
    #[prost(string, tag = "2")]
    pub code: String,
    #[prost(string, tag = "3")]
    pub token: String,
    #[prost(bool, tag = "5")]
    pub scanned: bool,
    #[prost(string, tag = "6")]
    pub account: String,
}

/// `Authentication.RevokeToken`
#[derive(Clone, PartialEq, Message)]
pub struct Revoke {
    #[prost(string, tag = "1")]
    pub token: String,
    #[prost(int32, optional, tag = "2")]
    pub action: Option<i32>,
}

// ---- the workshop -------------------------------------------------------

/// `PublishedFile.QueryFiles`
#[derive(Clone, PartialEq, Message)]
pub struct QueryFiles {
    #[prost(uint32, tag = "1")]
    pub sorting: u32,
    #[prost(uint32, tag = "2")]
    pub page: u32,
    #[prost(uint32, tag = "3")]
    pub per_page: u32,
    #[prost(uint32, tag = "4")]
    pub made_with: u32,
    #[prost(uint32, tag = "5")]
    pub app: u32,
    #[prost(string, repeated, tag = "6")]
    pub tags: Vec<String>,
    #[prost(string, repeated, tag = "7")]
    pub unwanted: Vec<String>,
    /// Not just one of them.
    #[prost(bool, tag = "8")]
    pub all_tags: bool,
    #[prost(string, tag = "11")]
    pub text: String,
    #[prost(uint32, tag = "14")]
    pub days: u32,
    #[prost(bool, tag = "17")]
    pub with_votes: bool,
    #[prost(bool, tag = "18")]
    pub with_tags: bool,
    #[prost(bool, tag = "22")]
    pub with_description: bool,
    #[prost(bool, tag = "37")]
    pub with_details: bool,
    #[prost(bool, tag = "38")]
    pub without_markup: bool,
}

#[derive(Clone, PartialEq, Message)]
pub struct Files {
    #[prost(uint32, tag = "1")]
    pub total: u32,
    #[prost(message, repeated, tag = "2")]
    pub files: Vec<File>,
}

#[derive(Clone, PartialEq, Message)]
pub struct File {
    #[prost(uint64, tag = "2")]
    pub id: u64,
    #[prost(uint64, tag = "8")]
    pub bytes: u64,
    #[prost(string, tag = "11")]
    pub preview: String,
    #[prost(string, tag = "16")]
    pub title: String,
    #[prost(string, tag = "18")]
    pub about: String,
    #[prost(uint32, tag = "20")]
    pub updated: u32,
    #[prost(uint32, tag = "36")]
    pub subscribers: u32,
    #[prost(message, repeated, tag = "52")]
    pub tags: Vec<Tag>,
    #[prost(message, optional, tag = "55")]
    pub votes: Option<Votes>,
}

#[derive(Clone, PartialEq, Message)]
pub struct Tag {
    #[prost(string, tag = "1")]
    pub tag: String,
}

#[derive(Clone, PartialEq, Message)]
pub struct Votes {
    #[prost(uint32, tag = "2")]
    pub up: u32,
    #[prost(uint32, tag = "3")]
    pub down: u32,
}

// ---- downloading --------------------------------------------------------

/// `PublishedFile.GetDetails`
#[derive(Clone, PartialEq, Message)]
pub struct GetDetails {
    #[prost(fixed64, repeated, packed = "false", tag = "1")]
    pub ids: Vec<u64>,
}

#[derive(Clone, PartialEq, Message)]
pub struct Details {
    #[prost(message, repeated, tag = "1")]
    pub files: Vec<Published>,
}

#[derive(Clone, PartialEq, Message)]
pub struct Published {
    #[prost(uint32, tag = "1")]
    pub result: u32,
    #[prost(uint32, tag = "5")]
    pub app: u32,
    /// Names the list of its files.
    #[prost(fixed64, tag = "14")]
    pub manifest: u64,
}

#[derive(Clone, PartialEq, Message)]
pub struct GetKey {
    #[prost(uint32, tag = "1")]
    pub depot: u32,
    #[prost(uint32, tag = "2")]
    pub app: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct DepotKey {
    #[prost(int32, optional, tag = "1")]
    pub result: Option<i32>,
    #[prost(bytes = "vec", tag = "3")]
    pub key: Vec<u8>,
}

/// `ContentServerDirectory.GetManifestRequestCode`
#[derive(Clone, PartialEq, Message)]
pub struct GetManifestCode {
    #[prost(uint32, tag = "1")]
    pub app: u32,
    #[prost(uint32, tag = "2")]
    pub depot: u32,
    #[prost(uint64, tag = "3")]
    pub manifest: u64,
    #[prost(string, tag = "4")]
    pub branch: String,
}

#[derive(Clone, PartialEq, Message)]
pub struct ManifestCode {
    #[prost(uint64, tag = "1")]
    pub code: u64,
}

/// `ContentServerDirectory.GetServersForSteamPipe`
#[derive(Clone, PartialEq, Message)]
pub struct GetServers {
    #[prost(uint32, tag = "2")]
    pub most: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct Servers {
    #[prost(message, repeated, tag = "1")]
    pub servers: Vec<Server>,
}

#[derive(Clone, PartialEq, Message)]
pub struct Server {
    #[prost(string, tag = "1")]
    pub kind: String,
    #[prost(bool, tag = "7")]
    pub only_china: bool,
    #[prost(string, tag = "8")]
    pub host: String,
    #[prost(string, tag = "9")]
    pub name: String,
    #[prost(string, tag = "12")]
    pub https: String,
    /// Empty if it has everything.
    #[prost(uint32, repeated, packed = "false", tag = "13")]
    pub apps: Vec<u32>,
}

/// The main part of a manifest.
#[derive(Clone, PartialEq, Message)]
pub struct Listing {
    #[prost(message, repeated, tag = "1")]
    pub files: Vec<Listed>,
}

#[derive(Clone, PartialEq, Message)]
pub struct Listed {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(uint64, tag = "2")]
    pub size: u64,
    #[prost(uint32, tag = "3")]
    pub flags: u32,
    #[prost(message, repeated, tag = "6")]
    pub chunks: Vec<Chunk>,
}

#[derive(Clone, PartialEq, Message)]
pub struct Chunk {
    /// Of what is in it, which is its name as well.
    #[prost(bytes = "vec", tag = "1")]
    pub sha: Vec<u8>,
    #[prost(uint64, tag = "3")]
    pub offset: u64,
    #[prost(uint32, tag = "4")]
    pub size: u32,
}

#[derive(Clone, PartialEq, Message)]
pub struct ListingFacts {
    #[prost(uint64, tag = "2")]
    pub manifest: u64,
    #[prost(bool, tag = "4")]
    pub encrypted: bool,
}
