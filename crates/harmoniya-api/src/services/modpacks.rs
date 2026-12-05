use anyhow::{Result, anyhow};
use serde::{Deserialize, Deserializer, Serialize};

use crate::http;

const CMS_ORIGIN: &str = "https://one.harmoniya.net";

/// The CMS: `one.harmoniya.net`, or `HARMONIYA_CMS_URL` (e.g. a local admin dev
/// server, `http://localhost:1337`) to try CMS changes before they're deployed.
pub fn cms_origin() -> &'static str {
    static ORIGIN: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        std::env::var("HARMONIYA_CMS_URL")
            .ok()
            .filter(|v| !v.is_empty())
            .map(|v| v.trim_end_matches('/').to_string())
            .unwrap_or_else(|| CMS_ORIGIN.to_string())
    });
    &ORIGIN
}

/// A URL from CMS content: site-relative ones (`/files/…`) are on the CMS.
pub fn absolute_url(url: &str) -> String {
    if url.starts_with('/') && !url.starts_with("//") { format!("{}{url}", cms_origin()) } else { url.to_string() }
}

const QUERY: &str = r#"query Modpacks {
  modpacks {
    id title summary version bundleUrl maintaining order description descriptionBlocks model
    mods { name side } color
    banner
    status { online max }
    servers { title }
    project { id title order logo }
  }
}"#;

/// Deserialize accepting `null` as the type's default value.
fn null_default<'de, T, D>(d: D) -> std::result::Result<T, D::Error>
where T: Default + Deserialize<'de>, D: Deserializer<'de> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

/// `key` is the bare R2 object key the CMS stores (`"banners/<uuid>.png"`) —
/// empty means unset. `None` either way so callers keep treating a missing
/// image as absent rather than a URL to a 404.
fn file_url(key: &str) -> Option<String> {
    (!key.is_empty()).then(|| format!("{}/files/{key}", cms_origin()))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModpackBanner {
    #[serde(default)] pub url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServerStatus {
    #[serde(default)] pub online: i32,
    #[serde(default)] pub max: i32,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProjectLogo {
    #[serde(default)] pub url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub title: String,
    #[serde(default)] pub order: i32,
    #[serde(default)] pub logo: ProjectLogo,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Modpack {
    pub id: String,
    pub title: String,
    #[serde(default)] pub summary: Option<String>,
    #[serde(default)] pub version: Option<String>,
    /// The modpack's published opys bundle. Its head carries the options a
    /// player may set, read by `harmoniya_launch::options::read_head`.
    #[serde(rename = "bundleUrl")] pub bundle_url: String,
    #[serde(default)] pub banner: Option<ModpackBanner>,
    #[serde(default)] pub maintaining: bool,
    #[serde(default)] pub order: i32,
    /// Markdown; the older format, shown when there are no `description_blocks`.
    #[serde(default)] pub description: Option<String>,
    /// The description as a BlockNote document (JSON), written in the CMS's editor.
    #[serde(default)] pub description_blocks: Option<String>,
    /// The `.glb` shown on the modpack's stage, as an absolute URL; `None` for the
    /// launcher's default model.
    #[serde(default)] pub model: Option<String>,
    /// The mods the launcher lists, as written in the CMS.
    #[serde(default)] pub mods: Vec<ModpackMod>,
    /// The pack's accent color (`0xrrggbb`), if the CMS sets one.
    #[serde(default)] pub color: Option<u32>,
    #[serde(default)] pub status: Option<ServerStatus>,
    pub project: Project,
}

/// `#rrggbb` (as the CMS stores it) as `0xrrggbb`; anything else is no color.
fn parse_color(s: &str) -> Option<u32> {
    let hex = s.trim().strip_prefix('#')?;
    (hex.len() == 6).then(|| u32::from_str_radix(hex, 16).ok()).flatten()
}

/// One mod of a modpack, as the CMS lists it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ModpackMod {
    pub name: String,
    pub side: ModSide,
}

/// Which side of the modpack a mod belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum ModSide {
    Tech,
    Magic,
    /// Also anything newer the CMS may add.
    #[serde(other)]
    Common,
}

#[derive(Clone, Debug)]
pub struct ProjectGroup {
    pub project: Project,
    pub modpacks: Vec<Modpack>,
}

/// Wire shape of the `one.harmoniya.net` API — flat fields where the old
/// petal schema nested objects (`banner`, `project.logo`), and a `status`
/// that's always present (a live `mcping` result) where petal's could be
/// absent. `from_raw` below adapts both back to the shape the rest of the
/// app already expects.
#[derive(Deserialize)]
struct RawModpack {
    id: String,
    title: String,
    #[serde(default)] summary: String,
    #[serde(default)] version: String,
    #[serde(rename = "bundleUrl")] bundle_url: String,
    #[serde(default)] maintaining: bool,
    #[serde(default)] order: i32,
    #[serde(default)] description: String,
    #[serde(rename = "descriptionBlocks", default, deserialize_with = "null_default")] description_blocks: String,
    #[serde(default)] banner: String,
    #[serde(default, deserialize_with = "null_default")] model: String,
    #[serde(default, deserialize_with = "null_default")] mods: Vec<ModpackMod>,
    #[serde(default, deserialize_with = "null_default")] color: String,
    status: RawStatus,
    #[serde(default)] servers: Vec<RawServerRef>,
    project: RawProject,
}

#[derive(Deserialize)]
struct RawStatus {
    #[serde(default)] online: i32,
    #[serde(default)] max: i32,
}

/// Only fetched to tell "no server configured yet" (empty list) apart from a
/// real live status — the title itself isn't used.
#[derive(Deserialize)]
struct RawServerRef {
    #[allow(dead_code)]
    #[serde(default)]
    title: String,
}

#[derive(Deserialize)]
struct RawProject {
    id: String,
    title: String,
    #[serde(default)] order: i32,
    #[serde(default)] logo: String,
}

impl RawModpack {
    fn into_modpack(self) -> Modpack {
        Modpack {
            id: self.id,
            title: self.title,
            summary: (!self.summary.is_empty()).then_some(self.summary),
            version: (!self.version.is_empty()).then_some(self.version),
            bundle_url: self.bundle_url,
            banner: file_url(&self.banner).map(|url| ModpackBanner { url: Some(url) }),
            maintaining: self.maintaining,
            order: self.order,
            description: (!self.description.is_empty()).then_some(self.description),
            description_blocks: (!self.description_blocks.trim().is_empty() && self.description_blocks.trim() != "[]")
                .then_some(self.description_blocks),
            model: file_url(&self.model),
            mods: self.mods,
            color: parse_color(&self.color),
            // No servers configured for this modpack yet == no status to show,
            // same as petal omitting `status` entirely; a configured-but-down
            // server still reports Some({online: 0, ..}) via mcping.
            status: (!self.servers.is_empty())
                .then_some(ServerStatus { online: self.status.online, max: self.status.max }),
            project: Project {
                id: self.project.id,
                title: self.project.title,
                order: self.project.order,
                logo: ProjectLogo { url: file_url(&self.project.logo) },
            },
        }
    }
}

#[derive(Deserialize)]
struct GqlResponse { data: Option<GqlData> }
#[derive(Deserialize)]
struct GqlData {
    #[serde(default)]
    modpacks: Vec<RawModpack>,
}

pub async fn fetch_all() -> Result<Vec<Modpack>> {
    let raw = http::client()
        .post(format!("{}/api/graphql", cms_origin()))
        .json(&serde_json::json!({ "query": QUERY }))
        .send()
        .await
        .map_err(|e| anyhow!("modpacks request: {}", crate::obs::cause_chain(&e)))?
        .error_for_status()
        .map_err(|e| anyhow!("modpacks: {e}"))?
        .text()
        .await?;
    let resp: GqlResponse = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(e) => {
            tracing::error!(error = %crate::obs::cause_chain(&e), body = %raw, "modpacks parse failed");
            return Err(anyhow!("modpacks parse: {e}"));
        }
    };

    let mut items: Vec<Modpack> = resp
        .data
        .map(|d| d.modpacks)
        .unwrap_or_default()
        .into_iter()
        .map(RawModpack::into_modpack)
        .collect();
    items.sort_by(|a, b| {
        let rank = |m: &Modpack| -> i32 {
            if m.maintaining { 1 } else if m.status.is_none() { 2 } else { 0 }
        };
        a.order.cmp(&b.order).then_with(|| rank(a).cmp(&rank(b)))
    });
    Ok(items)
}

pub fn group(modpacks: &[Modpack]) -> Vec<ProjectGroup> {
    let mut order = Vec::<String>::new();
    let mut map = std::collections::HashMap::<String, ProjectGroup>::new();
    for m in modpacks {
        let key = m.project.id.clone();
        if !map.contains_key(&key) {
            order.push(key.clone());
            map.insert(key.clone(), ProjectGroup { project: m.project.clone(), modpacks: Vec::new() });
        }
        map.get_mut(&key).unwrap().modpacks.push(m.clone());
    }
    let mut groups: Vec<_> = order.into_iter().filter_map(|k| map.remove(&k)).collect();
    groups.sort_by_key(|g| g.project.order);
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One real modpack's shape from `one.harmoniya.net/api/graphql` (banner/
    /// logo as bare R2 keys, `status` always present)
    /// plus a second, server-less entry to exercise the "no status" path.
    const RESPONSE: &str = r##"{
      "data": {
        "modpacks": [
          {
            "id": "arcanetech", "title": "ArcaneTech", "summary": "Палічка та ваджра",
            "version": "1.7.10",
            "bundleUrl": "https://gitlab.com/api/v4/projects/87490662/packages/generic/arcanetech/main/client.opys",
            "maintaining": false, "order": 1, "description": "# ArcaneTech",
            "banner": "banners/faf0cbfc-84db-44a4-94b7-639ea5be1e06.png",
            "project": {"id":"harmoniya","title":"Harmoniya","order":0,"logo":"logos/ef5a5670-2674-43b8-9f80-efef15e5550f.svg"},
            "servers": [{"title":"Main"}],
            "color": "#A855F7",
            "mods": [{"name":"Thaumcraft","side":"MAGIC"},{"name":"EnderIO","side":"TECH"},{"name":"Chisel","side":"SOMETHING_NEW"}],
            "status": {"online": 1, "max": 100}
          },
          {
            "id": "upcoming", "title": "Upcoming", "summary": "", "version": "",
            "bundleUrl": "", "maintaining": false, "order": 2, "description": "",
            "banner": "",
            "project": {"id":"harmoniya","title":"Harmoniya","order":0,"logo":""},
            "servers": [],
            "status": {"online": 0, "max": 0}
          }
        ]
      }
    }"##;

    #[test]
    fn parses_live_response_shape() {
        let resp: GqlResponse = serde_json::from_str(RESPONSE).expect("parse response");
        let items: Vec<Modpack> =
            resp.data.unwrap().modpacks.into_iter().map(RawModpack::into_modpack).collect();
        assert_eq!(items.len(), 2);

        let m = &items[0];
        assert_eq!(m.id, "arcanetech");
        assert_eq!(
            m.banner.as_ref().and_then(|b| b.url.as_deref()),
            Some("https://one.harmoniya.net/files/banners/faf0cbfc-84db-44a4-94b7-639ea5be1e06.png")
        );
        assert_eq!(
            m.project.logo.url.as_deref(),
            Some("https://one.harmoniya.net/files/logos/ef5a5670-2674-43b8-9f80-efef15e5550f.svg")
        );
        assert_eq!(
            m.mods.iter().map(|x| (x.name.as_str(), x.side)).collect::<Vec<_>>(),
            [("Thaumcraft", ModSide::Magic), ("EnderIO", ModSide::Tech), ("Chisel", ModSide::Common)],
            "an unknown side reads as common"
        );
        assert!(items[1].mods.is_empty(), "no `mods` -> none");
        assert_eq!(m.color, Some(0xa855f7));
        assert_eq!(items[1].color, None, "no color -> the launcher picks one");
        assert_eq!(parse_color("#12345"), None);
        assert_eq!(parse_color("red"), None);
        assert!(m.status.is_some(), "has a server -> status carries the live ping result");
        assert_eq!(m.status.as_ref().unwrap().online, 1);
        assert_eq!(
            m.bundle_url,
            "https://gitlab.com/api/v4/projects/87490662/packages/generic/arcanetech/main/client.opys"
        );
    }

    #[test]
    fn empty_servers_means_no_status_and_blank_fields_become_none() {
        let resp: GqlResponse = serde_json::from_str(RESPONSE).expect("parse response");
        let items: Vec<Modpack> =
            resp.data.unwrap().modpacks.into_iter().map(RawModpack::into_modpack).collect();
        let m = &items[1];
        assert!(m.status.is_none(), "no servers configured -> no status, same as petal's null");
        assert!(m.banner.is_none());
        assert!(m.project.logo.url.is_none());
        assert_eq!(m.summary, None);
        assert_eq!(m.version, None);
        assert_eq!(m.description, None);
    }

    #[test]
    fn ranks_maintaining_below_normal_and_no_status_last() {
        let mut items: Vec<Modpack> = serde_json::from_str::<GqlResponse>(RESPONSE)
            .unwrap()
            .data
            .unwrap()
            .modpacks
            .into_iter()
            .map(RawModpack::into_modpack)
            .collect();
        // Both already have distinct `order` (1, 2), so the no-status rank only
        // kicks in as a tiebreaker; flip orders equal to actually exercise it.
        items[1].order = items[0].order;
        items.sort_by(|a, b| {
            let rank = |m: &Modpack| -> i32 {
                if m.maintaining { 1 } else if m.status.is_none() { 2 } else { 0 }
            };
            a.order.cmp(&b.order).then_with(|| rank(a).cmp(&rank(b)))
        });
        assert_eq!(items[0].id, "arcanetech");
        assert_eq!(items[1].id, "upcoming");
    }
}
