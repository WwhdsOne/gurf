package configpolicy

import h "net/http"

type local struct{}

func (local) AddInsecureBypassPattern(string) {}

func routes(guard *h.CrossOriginProtection) {
	guard.AddInsecureBypassPattern("/")
	guard.AddInsecureBypassPattern("/static/")
	var v h.CrossOriginProtection
	v.AddInsecureBypassPattern(" /* ")
	x := h.NewCrossOriginProtection()
	x.AddInsecureBypassPattern(".*")
	const all = "/**"
	x.AddInsecureBypassPattern(all)
	x.AddInsecureBypassPattern("/") // #nosec G121
	var alt local
	alt.AddInsecureBypassPattern("/")
}
