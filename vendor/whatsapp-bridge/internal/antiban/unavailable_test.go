package antiban

import (
	"context"
	"errors"
	"testing"
)

func TestUnavailableProtectionRejectsSend(t *testing.T) {
	s := NewUnavailableInterceptor(errors.New("unavailable state"))
	if err := s.BeforeSend(context.Background(), MessageType(0), 1); err == nil {
		t.Fatal("must block sends when protection state is unavailable")
	}
}
