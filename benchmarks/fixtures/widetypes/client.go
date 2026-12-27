package client

import (
	"net/http"

	"example.org/widetypes/catalog"
)

func Check(current catalog.Report[error], old catalog.Archive[error], ok catalog.Report[bool]) {
	current.Load()
	catalog.Preview(old)
	ok.Load()
	if err := current.Load(); err != nil {
		return
	}
	catalog.Problem()
	catalog.Rejection()
	catalog.Ambiguous()
}

func Sum(current catalog.Report[uint], old catalog.Archive[uint]) uint {
	return uint(current.Load()) + uint(catalog.Preview(old))
}

func Status(current catalog.Report[*http.Response]) int {
	reply := current.Load()
	return reply.StatusCode
}

func Closed(old catalog.Archive[*http.Response]) int {
	reply := catalog.Preview(old)
	defer reply.Body.Close()
	return reply.StatusCode
}
