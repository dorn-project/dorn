PORTNAME=	tiny
DISTVERSION=	1.0
MASTER_SITES=	https://example.org/releases/${DISTVERSION}/
COMMENT=	A C++ library
LICENSE=	MIT
USES=		cmake compiler:c++17-lang
LIB_DEPENDS=	libdep.so:devel/dep
.include <bsd.port.mk>
