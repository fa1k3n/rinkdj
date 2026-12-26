#include "covers.h"
#include "ovcpart.h"
#include "ovcpclient.h"
#include "ovcpline.h"

Covers::Covers(OvcpClient *client, QObject *parent) : QObject(parent), m_client(client) {
    connect(ArtCache::instance(), &ArtCache::changed, this, &Covers::changed);
    connect(client, &OvcpClient::event, this, [this](const QString &name) {
        if (name == "MEDIA")
            m_asked.clear(); // a file may have a cover now
    });
}

bool Covers::ready(const QString &url) {
    ArtCache *cache = ArtCache::instance();
    if (!url.startsWith("clip:"))
        return cache->ready(url);
    if (!cache->image(url).isNull())
        return true;
    if (!m_client->connected() || m_asked.contains(url))
        return false;
    m_asked.insert(url); // once: a file without one keeps its made-up cover
    m_client->request("THUMBNAIL RETRIEVE " + OvcpLine::quote(url.mid(5)), [url](const OvcpMessage &m) {
        if (m.ok())
            ArtCache::instance()->put(url, QByteArray::fromBase64(m.body.value(0).toLatin1()));
    });
    return false;
}

int Covers::rev() const { return ArtCache::instance()->rev(); }
