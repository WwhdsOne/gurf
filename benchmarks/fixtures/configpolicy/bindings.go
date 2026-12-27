package configpolicy

import (
	ssl "crypto/tls"
	web "net/http"
)

const home = "/"
const page = "/" + "landing"
const suffix = "*"
const combined = home + suffix

func paths() {
	var guard web.CrossOriginProtection
	guard.AddInsecureBypassPattern(page)
	guard.AddInsecureBypassPattern(combined)
	guard.AddInsecureBypassPattern(home + "landing")
	guard.AddInsecureBypassPattern(home)
	p := new(web.CrossOriginProtection)
	p.AddInsecureBypassPattern(home)
	q := &web.CrossOriginProtection{}
	q.AddInsecureBypassPattern("/api/")
	q.AddInsecureBypassPattern("/.*")
	{
		q := local{}
		q.AddInsecureBypassPattern("/")
	}
}
func alternate(cb Review, flag bool) {
	var lower uint16 = ssl.VersionTLS11
	_ = ssl.Config{MinVersion: lower}
	_ = ssl.Config{MinVersion: ssl.VersionTLS13}
	var v ssl.Config
	v.VerifyPeerCertificate = cb
	v.SessionTicketsDisabled = true
	n := &ssl.Config{VerifyPeerCertificate: cb}
	n.VerifyConnection = nil
	s := ssl.Config{}
	s.VerifyPeerCertificate = cb
	s.SessionTicketsDisabled = flag
	var x ssl.Config
	x.PreferServerCipherSuites = flag
	x.PreferServerCipherSuites = true
}
func apply(c *ssl.Config, cb Review) {
	c.VerifyPeerCertificate = cb
}
