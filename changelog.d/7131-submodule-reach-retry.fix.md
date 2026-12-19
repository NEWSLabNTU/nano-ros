The check that every submodule pin can be fetched from its remote now retries when GitHub cannot be reached, instead of giving up on the first failed fetch. A missing commit still fails at once.
