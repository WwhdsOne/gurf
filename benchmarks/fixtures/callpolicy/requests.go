package callpolicy

import h "net/http"

func redirect(next *h.Request, previous []*h.Request) error {
	next.Header = previous[0].Header.Clone()
	next.Header.Set("Cookie", "")
	next.Header.Add("AUTHORIZATION", "")
	next.Header.Set("Content-Type", "")
	previous[0].Header.Set("Cookie", "")
	return nil
}
func independent(req *h.Request) {
	req.Header.Set("Cookie", "")
	req.ParseMultipartForm(1024)
	req.ParseForm()
	req.FormValue("name")
}
func guarded(out h.ResponseWriter, r *h.Request) error {
	r.Body = h.MaxBytesReader(out, r.Body, 512)
	return r.ParseMultipartForm(512)
}
func check(req *h.Request) error {
	return req.ParseMultipartForm(256)
}

type Form struct{}

func (Form) ParseMultipartForm(n int) {}
func unrelated(f Form) {
	f.ParseMultipartForm(32)
}
func callback() {
	_ = h.Client{CheckRedirect: func(r *h.Request, via []*h.Request) error {
		r.Header = via[0].Header
		r.Header.Set("Proxy-Authorization", "")
		return nil
	}}
}
