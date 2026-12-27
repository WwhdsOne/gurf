package fetch

import (
	"io"
	web "net/http"
)

func Ping(url string) {
	_, _ = Forward(url)
}

func Drain(req *web.Request) error {
	resp, err := web.DefaultClient.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	_, err = io.Copy(io.Discard, resp.Body)
	return err
}
