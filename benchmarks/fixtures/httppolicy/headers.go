package httppolicy

import (
	web "net/http"
	"net/http/httptest"
)

const length = "Content-" + "Length"

func shared(w web.ResponseWriter, value string) {
	w.Header().Set(length, value)
	w.Header().Set("transfer-encoding", value)
}

func cached(w web.ResponseWriter, value string) {
	h := w.Header()
	h.Set("Transfer-Encoding", value)
	h.Set(length, value)
	h.Set("TRANSFER-ENCODING", value)
}

func argument(h web.Header, value string) {
	h.Set("Transfer-Encoding", value)
	h.Set(length, value)
}

func separate(a, b web.ResponseWriter, value string) {
	a.Header().Set(length, value)
	b.Header().Set("Transfer-Encoding", value)
}

func unknown(h web.Header, key, value string) {
	h.Set(length, value)
	h.Set(key, value)
	h.Add("Transfer-Encoding", value)
}

func independent(value string) {
	h := make(web.Header)
	h.Set(length, value)
	h.Set("Transfer-Encoding", value)
}

func concrete(rec *httptest.ResponseRecorder, value string) {
	headers := rec.Header()
	headers.Set(length, value)
	headers.Set("Transfer-Encoding", value)
}
